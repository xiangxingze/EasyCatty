//! Windows prototype. This process owns the terminal, not the GPUI window.
mod ssh;
mod terminal;

use anyhow::{Context, Result, ensure};
use protocol::{Input, Request, Update, pipe};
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

async fn start(pipe: &mut NamedPipeServer) -> io::Result<Option<ssh::Session>> {
    let mut error = None;
    loop {
        protocol::send(pipe, &Update::Form(error.take())).await?;
        let target = match protocol::receive(pipe).await? {
            Request::Demo => return Ok(None),
            Request::Connect(target) => target,
            _ => return Err(io::ErrorKind::InvalidData.into()),
        };
        let verified = match ssh::Verified::connect(target).await {
            Ok(verified) => verified,
            Err(reason) => {
                error = Some(reason);
                continue;
            }
        };
        protocol::send(pipe, &Update::Password).await?;
        match protocol::receive(pipe).await? {
            Request::Cancel => continue,
            Request::Authenticate(credential) => match verified.login(credential).await {
                Ok(session) => return Ok(Some(session)),
                Err(reason) => error = Some(reason),
            },
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut desktop = Desktop::open().await?;
    let session = tokio::select! {
        result = start(&mut desktop.server) => match result {
            Ok(session) => session,
            Err(_) => return Ok(()),
        },
        _ = desktop.child.wait() => return Ok(()),
    };
    let (tx, rx) = mpsc::channel(128);
    let screen = Arc::new(Mutex::new(Terminal::new(session.is_none(), tx.clone())));
    println!("EasyCatty 正在运行。保留本控制台，关闭桌面窗口可分离会话。");
    let backend = async {
        if let Some(ssh) = session {
            ssh.run(screen.clone(), rx).await
        } else {
            demo_loop(screen.clone(), rx).await;
            Ok(())
        }
    };
    tokio::select! {
        result = backend => result,
        result = supervise(desktop, screen.clone(), tx) => result,
    }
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
            "\x1b[H\x1b[2JEasyCatty  /  离线演示\r\n\r\n会话已运行 {} 秒\r\n\r\n输入一段测试文字，关闭窗口后在控制台按 Enter 接回。\r\n此处不会执行命令。回车清空输入。\r\n\r\n> {text}",
            start.elapsed().as_secs()
        );
        screen.lock().await.feed(frame.as_bytes());
    }
}

async fn supervise(
    mut desktop: Desktop,
    screen: SharedTerminal,
    tx: mpsc::Sender<Input>,
) -> Result<()> {
    loop {
        let Desktop { server, mut child } = desktop;
        tokio::select! {
            result = child.wait() => { result?; }
            result = serve(server, &screen, &tx) => {
                if result.is_ok() { return Ok(()); } // Explicit End, not a lost window.
                if time::timeout(Duration::from_secs(2), child.wait()).await.is_err() {
                    child.kill().await?;
                }
            }
        }
        // A failed reattach must not drop a live SSH connection.
        loop {
            let (answer, choice) = oneshot::channel();
            std::thread::spawn(move || {
                let _ = answer.send(reattach_requested());
            });
            if !choice.await? {
                return Ok(());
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

async fn serve(
    pipe: NamedPipeServer,
    screen: &SharedTerminal,
    input: &mpsc::Sender<Input>,
) -> io::Result<()> {
    let (mut reader, mut writer) = tokio::io::split(pipe);
    let reading = async {
        loop {
            let cmd = match protocol::receive(&mut reader).await? {
                Request::Key(key) => key,
                Request::End => return Ok(()),
                _ => return Err(io::ErrorKind::InvalidData.into()),
            };
            if matches!(&cmd, Input::Text(s) if s.len() > 16_384) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            input
                .send(cmd)
                .await
                .map_err(|_| io::ErrorKind::BrokenPipe)?;
        }
    };
    let writing = async {
        let mut first = true;
        let mut tick = time::interval(Duration::from_millis(16));
        tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let frame = screen.lock().await.snapshot(first);
            if let Some(frame) = frame {
                protocol::send(&mut writer, &Update::Frame(frame)).await?;
                first = false;
            }
        }
    };
    // Only cancel a partially read/written frame when discarding the entire pipe.
    tokio::select! { result = reading => result, result = writing => result }
}
