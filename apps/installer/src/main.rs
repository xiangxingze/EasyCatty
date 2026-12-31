#![cfg_attr(not(test), windows_subsystem = "windows")]

mod shortcuts;

use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    ptr,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW, SYNCHRONIZE},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD, REG_SZ, RegCloseKey, RegCreateKeyExW,
            RegDeleteTreeW, RegSetValueExW,
        },
        Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            WaitForSingleObject,
        },
    },
    UI::WindowsAndMessaging::{
        IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_YESNO, MessageBoxW,
    },
};

const APP_NAME: &str = "EasyCatty";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\EasyCatty";
const BINARIES: [&str; 2] = ["session-host.exe", "desktop.exe"];
const ALL_FILES: [&str; 3] = ["session-host.exe", "desktop.exe", "uninstall.exe"];

#[cfg(embedded_payload)]
const EMBEDDED_HOST: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/session-host.exe"));
#[cfg(embedded_payload)]
const EMBEDDED_DESKTOP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/desktop.exe"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Ok,
    Canceled,
}

#[derive(Debug)]
enum Error {
    Deferred,
    Message(String),
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Message(e.to_string())
    }
}

struct Options {
    uninstall: bool,
    silent: bool,
    register: bool,
    dir: PathBuf,
    data_dir: PathBuf,
    payload_dir: Option<PathBuf>,
    wait_pid: Option<u32>,
    temp_self: bool,
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

fn message_box(text: &str, flags: u32) -> i32 {
    let text = wide(OsStr::new(text));
    let title = wide(OsStr::new("EasyCatty 安装程序"));
    // SAFETY: both pointers are NUL-terminated UTF-16 buffers valid for the call.
    unsafe { MessageBoxW(ptr::null_mut(), text.as_ptr(), title.as_ptr(), flags) }
}

fn default_dirs() -> Result<(PathBuf, PathBuf), Error> {
    let local = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| Error::Message("找不到 LOCALAPPDATA 目录。".into()))?;
    Ok((local.join("Programs").join(APP_NAME), local.join(APP_NAME)))
}

fn parse_args() -> Result<Options, Error> {
    let (default_dir, default_data) = default_dirs()?;
    let exe = env::current_exe()?;
    let is_uninstaller = exe
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|n| n.eq_ignore_ascii_case("uninstall.exe"));

    let mut uninstall = is_uninstaller;
    let mut silent = false;
    let mut custom_dir = false;
    let mut no_system = false;
    let mut force_register = false;
    let mut dir = default_dir;
    let mut data_dir = default_data;
    let mut payload_dir = None;
    let mut wait_pid = None;
    let mut temp_self = false;

    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--install" | "--upgrade") => uninstall = false,
            Some("--uninstall") => uninstall = true,
            Some("--silent") => silent = true,
            Some("--no-system") => no_system = true,
            Some("--register") => force_register = true,
            Some("--temp-self") => temp_self = true,
            Some("--dir") => {
                dir = PathBuf::from(
                    args.next()
                        .ok_or_else(|| Error::Message("缺少 --dir 参数。".into()))?,
                );
                custom_dir = true;
            }
            Some("--data-dir") => {
                data_dir = PathBuf::from(
                    args.next()
                        .ok_or_else(|| Error::Message("缺少 --data-dir 参数。".into()))?,
                );
            }
            Some("--payload-dir") => {
                payload_dir =
                    Some(PathBuf::from(args.next().ok_or_else(|| {
                        Error::Message("缺少 --payload-dir 参数。".into())
                    })?));
            }
            Some("--wait-pid") => {
                let raw = args
                    .next()
                    .and_then(|s| s.into_string().ok())
                    .and_then(|s| s.parse::<u32>().ok())
                    .ok_or_else(|| Error::Message("无效的 --wait-pid 参数。".into()))?;
                wait_pid = Some(raw);
            }
            _ => return Err(Error::Message("不支持的命令行参数。".into())),
        }
    }
    if !dir.is_absolute() || dir.parent().is_none() || !data_dir.is_absolute() {
        return Err(Error::Message(
            "安装目录和资料目录必须是非根目录的绝对路径。".into(),
        ));
    }
    Ok(Options {
        uninstall,
        silent,
        register: !no_system && (!custom_dir || force_register),
        dir,
        data_dir,
        payload_dir,
        wait_pid,
        temp_self,
    })
}

fn process_image(pid: u32) -> Option<PathBuf> {
    let mut buffer = vec![0u16; 32768];
    let mut len = buffer.len() as u32;
    // SAFETY: OpenProcess handle is wrapped in OwnedHandle; len is in UTF-16 code units.
    unsafe {
        let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if raw.is_null() {
            return None;
        }
        let handle = OwnedHandle::from_raw_handle(raw);
        if QueryFullProcessImageNameW(handle.as_raw_handle(), 0, buffer.as_mut_ptr(), &mut len) == 0
        {
            return None;
        }
    }
    Some(PathBuf::from(OsString::from_wide(&buffer[..len as usize])))
}

// Detect active EasyCatty processes in `install_dir`. Never terminate them.
fn has_active_process(install_dir: &Path) -> io::Result<bool> {
    let Ok(base) = install_dir.canonicalize() else {
        return Ok(false);
    };
    let targets: Vec<PathBuf> = BINARIES
        .iter()
        .filter_map(|name| base.join(name).canonicalize().ok())
        .collect();
    if targets.is_empty() {
        return Ok(false);
    }
    let me = std::process::id();
    // SAFETY: CreateToolhelp32Snapshot handle is closed by OwnedHandle on all exit paths.
    unsafe {
        let raw = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let snapshot = OwnedHandle::from_raw_handle(raw);
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snapshot.as_raw_handle(), &mut entry) != 0 {
            loop {
                if entry.th32ProcessID != 0
                    && entry.th32ProcessID != me
                    && let Some(image) = process_image(entry.th32ProcessID)
                    && let Ok(canon) = image.canonicalize()
                    && targets.iter().any(|t| t == &canon)
                {
                    return Ok(true);
                }
                if Process32NextW(snapshot.as_raw_handle(), &mut entry) == 0 {
                    break;
                }
            }
        }
    }
    Ok(false)
}

fn wait_for_pid(pid: u32) {
    // SAFETY: handle is wrapped in OwnedHandle and waited on with bounded timeout.
    unsafe {
        let raw = OpenProcess(SYNCHRONIZE, 0, pid);
        if !raw.is_null() {
            let handle = OwnedHandle::from_raw_handle(raw);
            WaitForSingleObject(handle.as_raw_handle(), 5000);
        }
    }
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn copy_atomic_noclobber(src: &Path, dst: &Path) -> io::Result<()> {
    let expected = fs::metadata(src)?.len();
    let parent = dst
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing parent"))?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut input = fs::File::open(src)?;
    let copied = io::copy(&mut input, &mut tmp)?;
    if copied != expected {
        return Err(io::Error::other("backup size mismatch"));
    }
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(dst).map_err(|e| e.error)?;
    Ok(())
}

fn backup_user_data(data_dir: &Path) -> Result<Option<PathBuf>, Error> {
    let db = data_dir.join("library.sqlite3");
    if !db.try_exists()? {
        return Ok(None);
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    for attempt in 0u32..100 {
        let stem = if attempt == 0 {
            format!("before-upgrade-{stamp}")
        } else {
            format!("before-upgrade-{stamp}-{attempt}")
        };
        let target = data_dir.join(format!("{stem}.sqlite3"));
        if target.exists() {
            continue;
        }
        copy_atomic_noclobber(&db, &target).map_err(|_| {
            Error::Message("升级前备份主机库失败，已停止升级。请检查磁盘空间和权限。".into())
        })?;
        for suffix in ["-wal", "-shm", "-journal"] {
            let sidecar = data_dir.join(format!("library.sqlite3{suffix}"));
            if sidecar.try_exists()? {
                let sidecar_dst = data_dir.join(format!("{stem}.sqlite3{suffix}"));
                copy_atomic_noclobber(&sidecar, &sidecar_dst)
                    .map_err(|_| Error::Message("升级前备份日志副本失败，已停止升级。".into()))?;
            }
        }
        return Ok(Some(target));
    }
    Err(Error::Message(
        "无法生成升级前备份文件名，已停止升级。".into(),
    ))
}

fn load_payload(payload_dir: Option<&Path>) -> Result<(Vec<u8>, Vec<u8>), Error> {
    if let Some(dir) = payload_dir {
        let host = fs::read(dir.join("session-host.exe"))
            .map_err(|_| Error::Message("找不到待安装的 session-host.exe。".into()))?;
        let desktop = fs::read(dir.join("desktop.exe"))
            .map_err(|_| Error::Message("找不到待安装的 desktop.exe。".into()))?;
        return Ok((host, desktop));
    }
    #[cfg(embedded_payload)]
    {
        return Ok((EMBEDDED_HOST.to_vec(), EMBEDDED_DESKTOP.to_vec()));
    }
    #[cfg(not(embedded_payload))]
    {
        Err(Error::Message(
            "当前测试安装器未内嵌程序，请通过 --payload-dir 指定目录。".into(),
        ))
    }
}

fn install_or_upgrade(
    install_dir: &Path,
    data_dir: &Path,
    host: &[u8],
    desktop: &[u8],
    self_bytes: &[u8],
    register: bool,
    fail_on_place: Option<&str>,
) -> Result<Option<PathBuf>, Error> {
    if has_active_process(install_dir)? {
        return Err(Error::Deferred);
    }
    let upgrading = BINARIES.iter().any(|name| install_dir.join(name).exists());
    let backup = if upgrading {
        backup_user_data(data_dir)?
    } else {
        None
    };

    fs::create_dir_all(install_dir)?;
    let staging = tempfile::Builder::new()
        .prefix(".staging-")
        .tempdir_in(install_dir)?;
    let rollback = tempfile::Builder::new()
        .prefix(".rollback-")
        .tempdir_in(install_dir)?;

    write_synced(&staging.path().join("session-host.exe"), host)?;
    write_synced(&staging.path().join("desktop.exe"), desktop)?;
    write_synced(&staging.path().join("uninstall.exe"), self_bytes)?;

    let mut backed_up = Vec::new();
    let mut placed = Vec::new();

    let swap = (|| -> io::Result<()> {
        for name in ALL_FILES {
            let live = install_dir.join(name);
            if live.exists() {
                fs::rename(&live, rollback.path().join(name))?;
                backed_up.push(name);
            }
        }
        for name in ALL_FILES {
            if fail_on_place == Some(name) {
                return Err(io::Error::other("injected swap failure"));
            }
            fs::rename(staging.path().join(name), install_dir.join(name))?;
            placed.push(name);
        }
        Ok(())
    })();

    if let Err(err) = swap {
        for name in placed.into_iter().rev() {
            let _ = fs::remove_file(install_dir.join(name));
        }
        for name in backed_up.into_iter().rev() {
            let _ = fs::rename(rollback.path().join(name), install_dir.join(name));
        }
        return Err(Error::Message(format!(
            "写入安装文件失败，已自动回滚原版本：{err}"
        )));
    }

    if register {
        register_uninstall(install_dir)?;
        shortcuts::sync(install_dir, true)
            .map_err(|e| Error::Message(format!("程序文件已安装，但未能创建全部快捷方式：{e}")))?;
    }
    Ok(backup)
}

fn uninstall(install_dir: &Path, register: bool) -> Result<(), Error> {
    if has_active_process(install_dir)? {
        return Err(Error::Deferred);
    }
    if register {
        shortcuts::sync(install_dir, false)?;
    }
    for name in ALL_FILES {
        let path = install_dir.join(name);
        if path.exists() {
            fs::remove_file(&path).map_err(|_| {
                Error::Message("无法移除程序文件，请确认没有 EasyCatty 进程占用后重试。".into())
            })?;
        }
    }
    if install_dir.exists() {
        let _ = fs::remove_dir(install_dir);
    }
    if register {
        unregister_uninstall()?;
    }
    Ok(())
}

fn reg_set_sz(key: HKEY, name: &str, value: &str) -> io::Result<()> {
    let name = wide(OsStr::new(name));
    let value = wide(OsStr::new(value));
    // SAFETY: key is an open registry handle; buffers are valid UTF-16 slices.
    let rc = unsafe {
        RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            REG_SZ,
            value.as_ptr().cast(),
            (value.len() * size_of::<u16>()) as u32,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(rc as i32));
    }
    Ok(())
}

fn reg_set_dword(key: HKEY, name: &str, value: u32) -> io::Result<()> {
    let name = wide(OsStr::new(name));
    let bytes = value.to_le_bytes();
    // SAFETY: key is an open registry handle; bytes is a 4-byte buffer.
    let rc = unsafe {
        RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            REG_DWORD,
            bytes.as_ptr(),
            bytes.len() as u32,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(rc as i32));
    }
    Ok(())
}

fn register_uninstall(install_dir: &Path) -> io::Result<()> {
    let subkey = wide(OsStr::new(UNINSTALL_KEY));
    let mut key: HKEY = ptr::null_mut();
    // SAFETY: valid HKCU handle, NUL-terminated subkey, valid output pointer.
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            ptr::null(),
            0,
            KEY_WRITE,
            ptr::null(),
            &mut key,
            ptr::null_mut(),
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(rc as i32));
    }
    let result = (|| {
        let uninstall_cmd = format!(
            "\"{}\" --uninstall --dir \"{}\" --register",
            install_dir.join("uninstall.exe").display(),
            install_dir.display()
        );
        reg_set_sz(key, "DisplayName", APP_NAME)?;
        reg_set_sz(key, "DisplayVersion", VERSION)?;
        reg_set_sz(key, "Publisher", APP_NAME)?;
        reg_set_sz(
            key,
            "DisplayIcon",
            &install_dir.join(BINARIES[0]).display().to_string(),
        )?;
        reg_set_sz(key, "InstallLocation", &install_dir.display().to_string())?;
        reg_set_sz(key, "UninstallString", &uninstall_cmd)?;
        reg_set_dword(key, "NoModify", 1)?;
        reg_set_dword(key, "NoRepair", 1)
    })();
    // SAFETY: key was opened by RegCreateKeyExW above.
    unsafe {
        RegCloseKey(key);
    }
    result
}

fn unregister_uninstall() -> io::Result<()> {
    let subkey = wide(OsStr::new(UNINSTALL_KEY));
    // SAFETY: valid HKCU handle and NUL-terminated subkey.
    let rc = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, subkey.as_ptr()) };
    if rc != ERROR_SUCCESS && rc != ERROR_FILE_NOT_FOUND {
        return Err(io::Error::from_raw_os_error(rc as i32));
    }
    Ok(())
}

fn relaunch_uninstall_from_temp(opts: &Options) -> Result<bool, Error> {
    let exe = env::current_exe()?;
    let Ok(exe_canon) = exe.canonicalize() else {
        return Ok(false);
    };
    let Ok(dir_canon) = opts.dir.canonicalize() else {
        return Ok(false);
    };
    if !exe_canon.starts_with(&dir_canon) {
        return Ok(false);
    }
    let tmp = env::temp_dir().join(format!("easycatty-uninstall-{}.exe", std::process::id()));
    fs::copy(&exe, &tmp)?;
    let mut cmd = Command::new(&tmp);
    cmd.arg("--uninstall")
        .arg("--dir")
        .arg(&opts.dir)
        .arg("--data-dir")
        .arg(&opts.data_dir)
        .arg("--wait-pid")
        .arg(std::process::id().to_string())
        .arg("--temp-self");
    if opts.silent {
        cmd.arg("--silent");
    }
    if opts.register {
        cmd.arg("--register");
    } else {
        cmd.arg("--no-system");
    }
    cmd.spawn()?;
    Ok(true)
}

fn schedule_self_delete() {
    if let Ok(exe) = env::current_exe() {
        let w = wide(exe.as_os_str());
        // SAFETY: NUL-terminated path for delayed removal after exit.
        unsafe {
            MoveFileExW(w.as_ptr(), ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT);
        }
    }
}

fn run() -> Result<Outcome, Error> {
    let opts = parse_args()?;
    if let Some(pid) = opts.wait_pid {
        wait_for_pid(pid);
    }
    if opts.uninstall {
        if !opts.silent && opts.wait_pid.is_none() {
            let prompt = format!(
                "将卸载 EasyCatty 程序文件（{}）。\n\n您的主机库、配置备份与资料目录（{}）将被完整保留。\n\n是否继续卸载？",
                opts.dir.display(),
                opts.data_dir.display()
            );
            if message_box(&prompt, MB_YESNO | MB_ICONWARNING) != IDYES {
                return Ok(Outcome::Canceled);
            }
        }
        if has_active_process(&opts.dir)? {
            return Err(Error::Deferred);
        }
        if relaunch_uninstall_from_temp(&opts)? {
            return Ok(Outcome::Ok);
        }
        uninstall(&opts.dir, opts.register)?;
        if opts.temp_self {
            schedule_self_delete();
        }
        let msg = format!(
            "EasyCatty 程序文件已卸载。\n用户资料目录已保留：{}",
            opts.data_dir.display()
        );
        println!("{msg}");
        if !opts.silent {
            message_box(&msg, MB_OK | MB_ICONINFORMATION);
        }
        return Ok(Outcome::Ok);
    }

    let upgrading = BINARIES.iter().any(|name| opts.dir.join(name).exists());
    if !opts.silent {
        let action = if upgrading { "升级" } else { "安装" };
        let prompt = format!(
            "将{action} EasyCatty {VERSION} 到：\n{}\n\n用户资料目录：{}\n升级前会自动备份主机库，且不会强制结束运行中的会话。\n\n是否继续？",
            opts.dir.display(),
            opts.data_dir.display()
        );
        if message_box(&prompt, MB_YESNO | MB_ICONINFORMATION) != IDYES {
            return Ok(Outcome::Canceled);
        }
    }
    let (host, desktop) = load_payload(opts.payload_dir.as_deref())?;
    let self_bytes = fs::read(env::current_exe()?)?;
    let backup = install_or_upgrade(
        &opts.dir,
        &opts.data_dir,
        &host,
        &desktop,
        &self_bytes,
        opts.register,
        None,
    )?;
    let mut msg = format!(
        "EasyCatty {VERSION} {}完成。\n安装目录：{}",
        if upgrading { "升级" } else { "安装" },
        opts.dir.display()
    );
    msg.push_str(if opts.register {
        "\n可从桌面快捷方式启动，或在开始菜单搜索 EasyCatty。"
    } else {
        "\n请运行安装目录中的 session-host.exe。"
    });
    if let Some(bak) = backup {
        msg.push_str(&format!("\n升级前已备份主机库：{}", bak.display()));
    }
    println!("{msg}");
    if !opts.silent {
        message_box(&msg, MB_OK | MB_ICONINFORMATION);
    }
    Ok(Outcome::Ok)
}

fn main() -> ExitCode {
    let silent = env::args().any(|a| a == "--silent");
    match run() {
        Ok(Outcome::Ok) => ExitCode::SUCCESS,
        Ok(Outcome::Canceled) => ExitCode::from(2),
        Err(Error::Deferred) => {
            let msg = "检测到 EasyCatty 正在运行（可能有活动会话或传输任务）。本次操作已延后，未强制结束会话进程。请先退出所有会话后再重试。";
            eprintln!("{msg}");
            if !silent {
                message_box(msg, MB_OK | MB_ICONWARNING);
            }
            ExitCode::from(3)
        }
        Err(Error::Message(msg)) => {
            eprintln!("{msg}");
            if !silent {
                message_box(&msg, MB_OK | MB_ICONERROR);
            }
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_install_upgrade_backup_and_uninstall_preserve_data() {
        let tmp = tempfile::tempdir().unwrap();
        let install_dir = tmp.path().join("Programs").join("EasyCatty");
        let data_dir = tmp.path().join("Data").join("EasyCatty");
        fs::create_dir_all(&data_dir).unwrap();
        let db = data_dir.join("library.sqlite3");
        let wal = data_dir.join("library.sqlite3-wal");
        fs::write(&db, b"synthetic-v1-db").unwrap();
        fs::write(&wal, b"synthetic-wal").unwrap();

        let bak1 = install_or_upgrade(
            &install_dir,
            &data_dir,
            b"host-v1",
            b"desktop-v1",
            b"setup-v1",
            false,
            None,
        )
        .unwrap();
        assert!(bak1.is_none());
        assert_eq!(
            fs::read(install_dir.join("session-host.exe")).unwrap(),
            b"host-v1"
        );
        assert_eq!(
            fs::read(install_dir.join("desktop.exe")).unwrap(),
            b"desktop-v1"
        );
        assert_eq!(
            fs::read(install_dir.join("uninstall.exe")).unwrap(),
            b"setup-v1"
        );

        let bak2 = install_or_upgrade(
            &install_dir,
            &data_dir,
            b"host-v2",
            b"desktop-v2",
            b"setup-v2",
            false,
            None,
        )
        .unwrap()
        .expect("upgrade must back up existing library");
        assert_eq!(fs::read(&bak2).unwrap(), b"synthetic-v1-db");
        let wal_bak = bak2.with_extension("sqlite3-wal");
        assert_eq!(fs::read(&wal_bak).unwrap(), b"synthetic-wal");
        assert_eq!(
            fs::read(install_dir.join("session-host.exe")).unwrap(),
            b"host-v2"
        );
        assert_eq!(
            fs::read(install_dir.join("desktop.exe")).unwrap(),
            b"desktop-v2"
        );
        assert_eq!(
            fs::read_dir(&install_dir).unwrap().count(),
            3,
            "no staging or rollback leftovers"
        );

        uninstall(&install_dir, false).unwrap();
        assert!(!install_dir.exists());
        assert_eq!(fs::read(&db).unwrap(), b"synthetic-v1-db");
        assert_eq!(fs::read(&bak2).unwrap(), b"synthetic-v1-db");
    }

    #[test]
    fn upgrade_swap_failure_rolls_back_atomically() {
        let tmp = tempfile::tempdir().unwrap();
        let install_dir = tmp.path().join("EasyCatty");
        let data_dir = tmp.path().join("Data");
        fs::create_dir_all(&data_dir).unwrap();
        fs::write(data_dir.join("library.sqlite3"), b"keep-me").unwrap();

        install_or_upgrade(
            &install_dir,
            &data_dir,
            b"host-old",
            b"desktop-old",
            b"setup-old",
            false,
            None,
        )
        .unwrap();

        let err = install_or_upgrade(
            &install_dir,
            &data_dir,
            b"host-new",
            b"desktop-new",
            b"setup-new",
            false,
            Some("desktop.exe"),
        );
        assert!(matches!(err, Err(Error::Message(_))));
        assert_eq!(
            fs::read(install_dir.join("session-host.exe")).unwrap(),
            b"host-old"
        );
        assert_eq!(
            fs::read(install_dir.join("desktop.exe")).unwrap(),
            b"desktop-old"
        );
        assert_eq!(
            fs::read(install_dir.join("uninstall.exe")).unwrap(),
            b"setup-old"
        );
        assert_eq!(fs::read_dir(&install_dir).unwrap().count(), 3);
    }

    #[test]
    fn active_session_host_defers_upgrade_and_uninstall_without_killing() {
        if env::var_os("EC_HOLD_PROCESS").is_some() {
            std::thread::sleep(std::time::Duration::from_secs(30));
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let install_dir = tmp.path().join("Install");
        let data_dir = tmp.path().join("Data");
        fs::create_dir_all(&install_dir).unwrap();
        fs::create_dir_all(&data_dir).unwrap();
        fs::write(data_dir.join("library.sqlite3"), b"live-db").unwrap();

        let me = env::current_exe().unwrap();
        let fake_host = install_dir.join("session-host.exe");
        fs::copy(&me, &fake_host).unwrap();
        fs::write(install_dir.join("desktop.exe"), b"old-desktop").unwrap();

        let mut child = Command::new(&fake_host)
            .env("EC_HOLD_PROCESS", "1")
            .args([
                "--exact",
                "tests::active_session_host_defers_upgrade_and_uninstall_without_killing",
            ])
            .spawn()
            .unwrap();

        let result = || {
            assert!(has_active_process(&install_dir).unwrap());
            let up = install_or_upgrade(
                &install_dir,
                &data_dir,
                b"new-host",
                b"new-desktop",
                b"new-setup",
                false,
                None,
            );
            assert!(matches!(up, Err(Error::Deferred)));
            let un = uninstall(&install_dir, false);
            assert!(matches!(un, Err(Error::Deferred)));
            // Process must still be running, never force-killed by the installer.
            assert!(child.try_wait().unwrap().is_none());
            assert_eq!(
                fs::read(install_dir.join("desktop.exe")).unwrap(),
                b"old-desktop"
            );
        };
        let catch = std::panic::catch_unwind(std::panic::AssertUnwindSafe(result));
        let _ = child.kill();
        let _ = child.wait();
        catch.unwrap();

        // Once closed, upgrade and uninstall proceed cleanly.
        assert!(!has_active_process(&install_dir).unwrap());
        let bak = install_or_upgrade(
            &install_dir,
            &data_dir,
            b"new-host",
            b"new-desktop",
            b"new-setup",
            false,
            None,
        )
        .unwrap()
        .expect("backup created after deferral cleared");
        assert_eq!(fs::read(&bak).unwrap(), b"live-db");
        assert_eq!(
            fs::read(install_dir.join("desktop.exe")).unwrap(),
            b"new-desktop"
        );

        uninstall(&install_dir, false).unwrap();
        assert!(!install_dir.exists());
        assert_eq!(
            fs::read(data_dir.join("library.sqlite3")).unwrap(),
            b"live-db"
        );
    }
}
