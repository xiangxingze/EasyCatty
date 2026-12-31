use std::{ffi::OsString, fs, io, os::windows::ffi::OsStringExt, path::Path};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
        },
        UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, KF_FLAG_CREATE, KF_FLAG_DONT_VERIFY,
            SHGetKnownFolderPath, SLGP_RAWPATH, ShellLink,
        },
    },
    core::{GUID, HSTRING, Interface},
};

pub(super) fn sync(dir: &Path, install: bool) -> io::Result<()> {
    // Both links are per-user. Known folders also cover redirected / OneDrive desktops.
    let update = |id: &GUID| -> io::Result<()> {
        let flags = if install {
            KF_FLAG_CREATE
        } else {
            KF_FLAG_DONT_VERIFY
        };
        // SAFETY: copy the shell-owned UTF-16 path before freeing it.
        let folder = unsafe {
            let path = SHGetKnownFolderPath(id, flags, None)?;
            let folder = OsString::from_wide(path.as_wide());
            CoTaskMemFree(Some(path.0.cast()));
            folder
        };
        shortcut(Path::new(&folder), dir, install)
    };
    // SAFETY: release all shell interfaces before balancing this thread's COM initialization.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let result = update(&FOLDERID_Programs).and(update(&FOLDERID_Desktop));
    unsafe { CoUninitialize() };
    result
}

fn shortcut(folder: &Path, dir: &Path, install: bool) -> io::Result<()> {
    let path = folder.join("EasyCatty.lnk");
    let target = dir.join(super::BINARIES[0]);
    let exists = path.try_exists()?;
    if !install && !exists {
        return Ok(());
    }
    // SAFETY: COM is initialized by the caller; all strings and buffers live through each call.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let file: IPersistFile = link.cast()?;
        let name = HSTRING::from(path.as_path());
        if exists {
            // Never overwrite or remove a user's unrelated shortcut with the same name.
            let mut buf = vec![0u16; 32768];
            let owned = file
                .Load(&name, STGM_READ)
                .and_then(|_| link.GetPath(&mut buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32))
                .is_ok()
                && buf.iter().position(|&c| c == 0).is_some_and(|n| {
                    OsString::from_wide(&buf[..n]).eq_ignore_ascii_case(target.as_os_str())
                });
            if !owned {
                return if install {
                    Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("同名快捷方式已存在：{}", path.display()),
                    ))
                } else {
                    Ok(())
                };
            }
            if !install {
                fs::remove_file(path)?;
            }
            return Ok(());
        }
        link.SetPath(&HSTRING::from(target.as_path()))?;
        link.SetWorkingDirectory(&HSTRING::from(dir))?;
        link.SetDescription(&HSTRING::from(super::APP_NAME))?;
        file.Save(&name, true)?;
    }
    Ok(())
}

#[test]
fn shortcut_is_idempotent_and_only_removed_by_its_owner() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path();
    let link = folder.join("EasyCatty.lnk");
    let dir = folder.join("安装 目录");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join(super::BINARIES[0]), b"fixture").unwrap();
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
    shortcut(folder, &dir, true).unwrap();
    shortcut(folder, &dir, true).unwrap();
    shortcut(folder, folder, false).unwrap();
    assert!(link.is_file());
    shortcut(folder, &dir, false).unwrap();
    assert!(!link.exists());
    unsafe { CoUninitialize() };
}
