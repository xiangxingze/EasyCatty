//! Exercise the real Windows host with 21 short-lived, headless desktop processes.
//! Uses only an offline demo, ephemeral test files, and local named pipes.
use protocol::{Input, Request, Update, pipe, receive, send};
use std::{process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Some(pid) = std::env::args().nth(1).and_then(|v| v.parse::<u32>().ok()) {
        return peer(pid).await;
    }

    let me = std::env::current_exe().unwrap();
    let dir = tempfile::tempdir_in(me.parent().unwrap()).unwrap();
    let host = dir.path().join("session-host.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_session-host"), &host).unwrap();
    std::fs::copy(me, dir.path().join("desktop.exe")).unwrap();
    let mut child = Command::new(host)
        .arg("--console")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    // Each blank line tells the console to attach one more desktop.
    let mut console = child.stdin.take().unwrap();
    console.write_all("\n".repeat(20).as_bytes()).await.unwrap();
    drop(console);
    let out = timeout(Duration::from_secs(35), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(out.status.success());
    let output = String::from_utf8_lossy(&out.stdout);
    let expected: Vec<_> = (0..=20).map(|i| format!("[attach:{i}]")).collect();
    assert_eq!(output.matches("[attach:").count(), expected.len());
    assert!(expected.iter().all(|s| output.contains(s)));
    assert!(output.contains("[ended]"));
    println!("PASS: offline host survived 20 desktop replacements, no lost or replayed input");
}

async fn peer(pid: u32) {
    pipe::verify_host_image(pid).unwrap();
    let mut pipe = pipe::connect(pid).unwrap();
    let mut event = receive(&mut pipe).await.unwrap();
    if matches!(event, Update::Form(None)) {
        send(&mut pipe, &Request::Demo).await.unwrap();
        event = receive(&mut pipe).await.unwrap();
    }
    let Update::Layout(tabs, Some(1)) = event else {
        panic!("expected restored tab")
    };
    assert_eq!(tabs.len(), 1);
    assert!(tabs[0].online && tabs[0].connection.is_none());
    event = receive(&mut pipe).await.unwrap();
    let count = loop {
        let Update::Frame(1, frame) = event else {
            panic!("expected demo frame")
        };
        assert!(frame.demo);
        if let Some(line) = frame.lines.iter().find(|s| s.starts_with('>')) {
            break line.bytes().filter(|&c| c == b'x').count();
        }
        event = receive(&mut pipe).await.unwrap();
    };
    println!("[attach:{count}]");
    if count == 20 {
        send(&mut pipe, &Request::End).await.unwrap();
        while let Ok(Update::Frame(1, _)) = receive(&mut pipe).await {}
        println!("[ended]");
        return;
    }
    send(&mut pipe, &Request::Key(1, Input::Text("x".into())))
        .await
        .unwrap();
    loop {
        let Update::Frame(1, frame) = receive(&mut pipe).await.unwrap() else {
            panic!("demo ended early")
        };
        if frame
            .lines
            .iter()
            .any(|s| s == &format!("> {}", "x".repeat(count + 1)))
        {
            break;
        }
    }
}
