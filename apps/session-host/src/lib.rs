//! Shared session engine: supervised on Windows and embedded on Unix.
mod archive;
mod files;
#[cfg_attr(unix, path = "local_unix.rs")]
mod local;
mod metrics;
mod ssh;
mod terminal;
mod transfer;
#[cfg(windows)]
pub mod tray;
mod tunnels;
pub mod workspace;

use protocol::Input;
use std::{sync::Arc, time::Duration};
use terminal::Terminal;
use tokio::{
    sync::{Mutex, mpsc},
    time::{self, Instant},
};

type SharedTerminal = Arc<Mutex<Terminal>>;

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
            "\x1b[H\x1b[2JEasyCatty  /  离线演示\r\n\r\n会话已运行 {} 秒\r\n\r\n输入测试文字，试试在标签间切换。\r\n此处不会执行命令。回车清空输入。\r\n\r\n> {text}",
            start.elapsed().as_secs()
        );
        screen.lock().await.feed(frame.as_bytes());
    }
}
