//! Windows ConPTY local shell hosted inside session-host so it survives UI detaches.
use crate::SharedTerminal;
use anyhow::{Result, bail};
use protocol::{Input, Size};
use std::{
    ffi::{OsStr, OsString},
    io,
    mem::size_of,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr,
};
use tokio::sync::mpsc;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, S_OK},
    Storage::FileSystem::{ReadFile, WriteFile},
    System::{
        Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole},
        Pipes::CreatePipe,
        SystemInformation::GetSystemDirectoryW,
        Threading::{
            CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
            InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, STARTUPINFOEXW,
            TerminateProcess, UpdateProcThreadAttribute,
        },
    },
};

struct Handle(HANDLE);
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(self.0) };
        }
    }
}

struct Pty {
    hpc: HPCON,
    process: Handle,
    _thread: Handle,
    in_write: Handle,
}
unsafe impl Send for Pty {}

impl Drop for Pty {
    fn drop(&mut self) {
        unsafe {
            ClosePseudoConsole(self.hpc);
            TerminateProcess(self.process.0, 0);
        }
    }
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect()
}

// Neither the portable app directory nor the working directory is a trusted shell source.
pub(super) fn system_shells() -> io::Result<(PathBuf, PathBuf)> {
    let mut buf = vec![0u16; 32768];
    // SAFETY: the writable buffer length is supplied in WCHARs.
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    if len >= buf.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let dir = PathBuf::from(OsString::from_wide(&buf[..len]));
    Ok((
        dir.join(r"WindowsPowerShell\v1.0\powershell.exe"),
        dir.join("cmd.exe"),
    ))
}

fn spawn_conpty(size: Size) -> Result<(Pty, Handle)> {
    let (powershell, cmd) = system_shells()?;
    unsafe {
        let (mut in_read, mut in_write) = (ptr::null_mut(), ptr::null_mut());
        let (mut out_read, mut out_write) = (ptr::null_mut(), ptr::null_mut());
        if CreatePipe(&mut in_read, &mut in_write, ptr::null(), 0) == 0 {
            bail!("CreatePipe(in) failed");
        }
        let in_read = Handle(in_read);
        let in_write = Handle(in_write);
        if CreatePipe(&mut out_read, &mut out_write, ptr::null(), 0) == 0 {
            bail!("CreatePipe(out) failed");
        }
        let out_read = Handle(out_read);
        let out_write = Handle(out_write);

        let coord = COORD {
            X: size.cols as i16,
            Y: size.rows as i16,
        };
        let mut hpc: HPCON = 0;
        if CreatePseudoConsole(coord, in_read.0, out_write.0, 0, &mut hpc) != S_OK {
            bail!("CreatePseudoConsole failed");
        }
        // Close PTY-owned pipe ends so output reaches EOF cleanly when the shell exits.
        drop(in_read);
        drop(out_write);

        let mut attr_len = 0usize;
        InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut attr_len);
        let mut attr_buf = vec![0u8; attr_len];
        let attr_list = attr_buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        if InitializeProcThreadAttributeList(attr_list, 1, 0, &mut attr_len) == 0 {
            ClosePseudoConsole(hpc);
            bail!("InitializeProcThreadAttributeList failed");
        }
        if UpdateProcThreadAttribute(
            attr_list,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            hpc as *const _,
            size_of::<HPCON>(),
            ptr::null_mut(),
            ptr::null(),
        ) == 0
        {
            DeleteProcThreadAttributeList(attr_list);
            ClosePseudoConsole(hpc);
            bail!("UpdateProcThreadAttribute failed");
        }

        let mut si: STARTUPINFOEXW = std::mem::zeroed();
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        si.lpAttributeList = attr_list;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let mut start = |path: &Path, args: &str| {
            let application = wide(path);
            let mut command_line = wide(args);
            CreateProcessW(
                application.as_ptr(),
                command_line.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT,
                ptr::null(),
                ptr::null(),
                &si.StartupInfo,
                &mut pi,
            ) != 0
        };
        let ok = start(&powershell, "powershell.exe -NoLogo") || start(&cmd, "cmd.exe");
        DeleteProcThreadAttributeList(attr_list);
        if !ok {
            ClosePseudoConsole(hpc);
            bail!("CreateProcessW failed");
        }
        let pty = Pty {
            hpc,
            process: Handle(pi.hProcess),
            _thread: Handle(pi.hThread),
            in_write,
        };
        Ok((pty, out_read))
    }
}

pub async fn run(screen: SharedTerminal, mut input: mpsc::Receiver<Input>) {
    let Ok((pty, out_read)) = spawn_conpty(Size::INITIAL) else {
        screen
            .lock()
            .await
            .feed("无法启动本地终端（Windows ConPTY）。\r\n".as_bytes());
        return;
    };
    let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        let _keep = out_read;
        let mut buf = [0u8; 4096];
        loop {
            let mut read = 0u32;
            let ok = unsafe {
                ReadFile(
                    _keep.0,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut read,
                    ptr::null_mut(),
                )
            };
            if ok == 0 || read == 0 {
                break;
            }
            if out_tx.blocking_send(buf[..read as usize].to_vec()).is_err() {
                break;
            }
        }
    });
    let (write_tx, mut write_rx) = mpsc::channel::<Vec<u8>>(64);
    let in_write = pty.in_write.0 as usize;
    std::thread::spawn(move || {
        let handle = in_write as HANDLE;
        while let Some(bytes) = write_rx.blocking_recv() {
            let mut written = 0u32;
            let ok = unsafe {
                WriteFile(
                    handle,
                    bytes.as_ptr(),
                    bytes.len() as u32,
                    &mut written,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                break;
            }
        }
    });

    loop {
        tokio::select! {
            chunk = out_rx.recv() => match chunk {
                Some(bytes) => screen.lock().await.feed(&bytes),
                None => break,
            },
            cmd = input.recv() => match cmd {
                Some(Input::Resize(size)) => {
                    let size = size.bounded();
                    unsafe {
                        ResizePseudoConsole(
                            pty.hpc,
                            COORD {
                                X: size.cols as i16,
                                Y: size.rows as i16,
                            },
                        );
                    }
                    screen.lock().await.resize(size);
                }
                Some(Input::Arrow(dir)) => {
                    let text = screen.lock().await.arrow(dir);
                    if write_tx.send(text.into_bytes()).await.is_err() {
                        break;
                    }
                }
                Some(Input::Text(text)) => {
                    if write_tx.send(text.into_bytes()).await.is_err() {
                        break;
                    }
                }
                None => break,
            }
        }
    }
    drop(write_tx);
    drop(pty);
}
