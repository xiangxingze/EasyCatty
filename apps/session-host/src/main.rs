#![cfg_attr(not(test), windows_subsystem = "windows")]
//! The host owns every session, not the GPUI window.
mod archive;
mod files;
mod local;
mod metrics;
mod ssh;
mod terminal;
mod transfer;
mod tray;
mod tunnels;
mod workspace;

use anyhow::{Context, Result, ensure};
use protocol::{Input, pipe};
use std::{
    io::{self, Write},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use terminal::Terminal;
use tokio::{net::windows::named_pipe::NamedPipeServer, process::Child};
use tokio::{
    process::Command,
    sync::{Mutex, mpsc, oneshot},
    time::{self, Instant},
};

type SharedTerminal = Arc<Mutex<Terminal>>;

struct Desktop {
    server: NamedPipeServer,
    child: Child,
}

impl Desktop {
    async fn open() -> Result<Self> {
        let path = std::env::current_exe()?.with_file_name("desktop.exe");
        ensure!(path.is_file(), "Start the host next to desktop.exe");
        let server = pipe::listen()?;
        let mut child = Command::new(path)
            .arg(std::process::id().to_string())
            .stdin(Stdio::null())
            .spawn()
            .context("Cannot open desktop.exe")?;
        let id = child.id().context("Desktop did not start")?;
        tokio::select! {
            result = server.connect() => result?,
            _ = child.wait() => anyhow::bail!("Desktop closed before attach"),
            _ = time::sleep(Duration::from_secs(15)) => anyhow::bail!("Desktop attach timed out"),
        }
        pipe::verify_desktop(&server, id)?;
        Ok(Self { server, child })
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let desktop = Desktop::open().await?;
    supervise(desktop).await
}

// The demo never starts a shell, opens a socket or interprets user text as a command.
async fn demo_loop(screen: SharedTerminal, mut input: mpsc::Receiver<Input>) {
    let start = Instant::now();
    let mut tick = time::interval(Duration::from_secs(1));
    let mut text = String::new();
    loop {
        tokio::select! {
            _ = tick.tick() => {},
            event = input.recv() => match event {
                Some(Input::Resize(size)) => screen.lock().await.resize(size),
                Some(Input::Text(s)) => for c in s.chars() {
                    match c {
                        '\r' | '\x03' => text.clear(),
                        '\x7f' => { text.pop(); }
                        c if !c.is_control() && text.len() < 256 => text.push(c),
                        _ => {}
                    }
                },
                Some(Input::Arrow(_)) => continue,
                None => return,
            }
        }
        let frame = format!(
            "\x1b[H\x1b[2JEasyCatty  /  离线演示\r\n\r\n会话已运行 {} 秒\r\n\r\n输入测试文字，保留并关闭窗口后从系统托盘接回。\r\n此处不会执行命令。回车清空输入。\r\n\r\n> {text}",
            start.elapsed().as_secs()
        );
        screen.lock().await.feed(frame.as_bytes());
    }
}

async fn supervise(mut desktop: Desktop) -> Result<()> {
    let mut workspace = workspace::Workspace::default();
    let console = std::env::args().nth(1).as_deref() == Some("--console");
    loop {
        let Desktop { server, mut child } = desktop;
        tokio::select! {
            result = child.wait() => { result?; }
            result = workspace.serve(server) => {
                if result.is_ok() { return Ok(()); } // Explicit End, not a lost window.
                if time::timeout(Duration::from_secs(2), child.wait()).await.is_err() {
                    child.kill().await?;
                }
            }
        }
        if workspace.is_empty() {
            return Ok(());
        }
        // A failed reattach must not drop a live SSH connection.
        loop {
            let (answer, choice) = oneshot::channel();
            let items = workspace.tray_items();
            std::thread::spawn(move || {
                let action = if console { None } else { tray::wait(&items) };
                let _ = answer.send(action.unwrap_or_else(|| {
                    if reattach_requested() {
                        tray::Action::Open
                    } else {
                        tray::Action::End
                    }
                }));
            });
            match choice.await? {
                tray::Action::End => return Ok(()),
                tray::Action::Tab(id) => {
                    workspace.select(id);
                }
                tray::Action::Open => workspace.resume(),
            }
            match Desktop::open().await {
                Ok(next) => {
                    desktop = next;
                    break;
                }
                Err(_) => eprintln!("无法打开窗口，会话仍在运行，可以重试。"),
            }
        }
    }
}

fn reattach_requested() -> bool {
    loop {
        let mut line = String::new();
        print!("会话保留中：按 Enter 接回，输入 q 并回车结束 > ");
        let _ = io::stdout().flush();
        if !matches!(io::stdin().read_line(&mut line), Ok(n) if n > 0) {
            return false;
        }
        match line.trim() {
            "" => return true,
            "q" | "Q" => return false,
            _ => continue,
        }
    }
}
