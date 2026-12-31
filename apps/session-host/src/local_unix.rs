//! Local Unix shell on a real PTY. The session owns the child and the controller.
use crate::SharedTerminal;
use protocol::{Input, Size};
use rustix::{
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
    process::{ioctl_tiocsctty, setsid},
    termios::{Winsize, tcsetwinsize},
};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::BorrowedFd,
    path::PathBuf,
};
use tokio::{
    io::{Interest, unix::AsyncFd},
    process::Command,
    sync::mpsc,
};

fn winsize(size: Size) -> Winsize {
    Winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

pub async fn run(screen: SharedTerminal, input: mpsc::Receiver<Input>) {
    let shell = std::env::var_os("SHELL")
        .map(PathBuf::from)
        .filter(|s| s.is_absolute())
        .unwrap_or_else(|| {
            PathBuf::from(if cfg!(target_os = "macos") {
                "/bin/zsh"
            } else {
                "/bin/sh"
            })
        });
    if let Err(e) = session(&screen, input, shell).await {
        // Linux PTYs report EIO when the last slave closes.
        if e.raw_os_error() != Some(rustix::io::Errno::IO.raw_os_error()) {
            screen
                .lock()
                .await
                .feed("本地终端已中断，请检查登录 Shell。\r\n".as_bytes());
        }
    }
}

async fn session(
    screen: &SharedTerminal,
    mut input: mpsc::Receiver<Input>,
    shell: PathBuf,
) -> io::Result<()> {
    let pty = rustix_openpty::openpty(None, Some(&winsize(Size::INITIAL)))?;
    fcntl_setfl(
        &pty.controller,
        fcntl_getfl(&pty.controller)? | OFlags::NONBLOCK,
    )?;
    let fd = AsyncFd::new(File::from(pty.controller))?;
    let mut cmd = Command::new(shell);
    cmd.env("TERM", "xterm-256color")
        .stdin(pty.user.try_clone()?)
        .stdout(pty.user.try_clone()?)
        .stderr(pty.user)
        .kill_on_drop(true);
    if let Some(home) = std::env::home_dir() {
        cmd.current_dir(home);
    }
    // SAFETY: only async-signal-safe syscalls after fork; stdio has been
    // connected to the slave by Command before pre_exec runs.
    unsafe {
        cmd.pre_exec(|| {
            setsid()?;
            ioctl_tiocsctty(BorrowedFd::borrow_raw(0))?;
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    drop(cmd);
    let read = async {
        let mut buf = [0u8; 16384];
        loop {
            let n = fd
                .async_io(Interest::READABLE, |mut f| f.read(&mut buf))
                .await?;
            if n == 0 {
                return Ok(());
            }
            screen.lock().await.feed(&buf[..n]);
        }
    };
    let write = async {
        while let Some(msg) = input.recv().await {
            let text = match msg {
                Input::Resize(size) => {
                    let size = size.bounded();
                    tcsetwinsize(fd.get_ref(), winsize(size))?;
                    screen.lock().await.resize(size);
                    continue;
                }
                Input::Arrow(dir) => screen.lock().await.arrow(dir),
                Input::Text(text) => text,
            };
            let mut bytes = text.as_bytes();
            while !bytes.is_empty() {
                let n = fd
                    .async_io(Interest::WRITABLE, |mut f| f.write(bytes))
                    .await?;
                if n == 0 {
                    return Err(io::ErrorKind::WriteZero.into());
                }
                bytes = &bytes[n..];
            }
        }
        Ok(())
    };
    tokio::select! {
        result = read => result,
        result = write => result,
        result = child.wait() => result.map(|_| ()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Arc, time::Duration};
    use tokio::{sync::Mutex, time};

    #[tokio::test]
    async fn shell_reads_input_and_reports_the_resized_pty() {
        let (tx, rx) = mpsc::channel(8);
        let screen = Arc::new(Mutex::new(crate::Terminal::new(false, tx.clone())));
        let backend = screen.clone();
        let task = tokio::spawn(async move { session(&backend, rx, "/bin/sh".into()).await });
        tx.send(Input::Resize(Size { cols: 93, rows: 27 }))
            .await
            .unwrap();
        tx.send(Input::Text("stty size\r".into())).await.unwrap();
        time::timeout(Duration::from_secs(10), async {
            loop {
                let frame = screen.lock().await.snapshot(true).unwrap();
                if frame.lines.iter().any(|line| line.contains("27 93")) {
                    break;
                }
                time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("missing PTY output");
        task.abort();
        let _ = task.await;
    }
}
