//! Ten isolated SSH transports. The server only echoes fixed markers, never executes input.
#[path = "loopback/faults.rs"]
mod faults;
#[path = "loopback/large.rs"]
mod large;
#[path = "loopback/sftp.rs"]
mod sftp;
use protocol::{Connection, Credential, Input, Request, Target, Update, pipe, receive, send};
use russh::{
    Channel, ChannelId, Pty,
    keys::{Algorithm, HashAlg, PrivateKey},
    server::{self, Session},
};
use std::{
    env, fs,
    net::Ipv4Addr,
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, windows::named_pipe::NamedPipeClient},
    process::Command,
    time::{sleep, timeout},
};

const COUNT: u64 = 10;
struct Echo {
    id: u64,
    secret: String,
    received: Arc<Mutex<Vec<String>>>,
    root: std::path::PathBuf,
    shell: Option<ChannelId>,
    cut: Option<Arc<std::net::TcpStream>>,
    channels: std::collections::HashMap<ChannelId, Channel<server::Msg>>,
}
impl server::Handler for Echo {
    type Error = russh::Error;
    async fn auth_password(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<server::Auth, Self::Error> {
        Ok(
            if user == format!("test-{}", self.id) && password == self.secret {
                server::Auth::Accept
            } else {
                server::Auth::reject()
            },
        )
    }
    async fn channel_open_session(
        &mut self,
        channel: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }
    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        s: &mut Session,
    ) -> Result<(), Self::Error> {
        if name != "sftp" {
            return s.channel_failure(id);
        }
        let channel = self.channels.remove(&id).unwrap();
        s.channel_success(id)?;
        russh_sftp::server::run(
            channel.into_stream(),
            sftp::Sandbox {
                root: self.root.clone(),
                listed: false,
                file: None,
                cut: self.cut.clone(),
            },
        )
        .await;
        Ok(())
    }
    async fn pty_request(
        &mut self,
        id: ChannelId,
        _: &str,
        _: u32,
        _: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        s: &mut Session,
    ) -> Result<(), Self::Error> {
        s.channel_success(id)
    }
    async fn shell_request(&mut self, id: ChannelId, s: &mut Session) -> Result<(), Self::Error> {
        s.channel_success(id)?;
        self.shell = Some(id);
        self.channels.remove(&id);
        let handle = s.handle();
        let source = self.id;
        tokio::spawn(async move {
            // Keep row one for acknowledgments. Refresh eight rows every 20 ms.
            let mut timer = tokio::time::interval(Duration::from_millis(20));
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            for seq in 0u64.. {
                timer.tick().await;
                let text = format!(
                    "\x1b[2;1H{}",
                    format!("stream-{source:02}:{seq:010} {}\r\n", ".".repeat(48)).repeat(8)
                );
                if handle.data(id, text.into_bytes()).await.is_err() {
                    break;
                }
            }
        });
        Ok(())
    }
    async fn data(
        &mut self,
        id: ChannelId,
        data: &[u8],
        s: &mut Session,
    ) -> Result<(), Self::Error> {
        if Some(id) != self.shell {
            return Ok(());
        }
        let marker = std::str::from_utf8(data).unwrap();
        self.received.lock().unwrap().push(marker.to_owned());
        if marker == "disconnect" {
            s.eof(id)?;
            return s.close(id);
        }
        s.data(id, format!("\x1b[H\x1b[2K{marker}").into_bytes())
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let arg = env::args().nth(1).unwrap_or_default();
    if let Ok(pid) = arg.parse::<u32>() {
        return peer(pid).await;
    }
    timeout(
        Duration::from_secs(if arg == "--large" { 1200 } else { 65 }),
        run(arg == "--gui" || arg == "--paste", arg == "--paste"),
    )
    .await
    .expect("workspace timeout");
}

async fn run(gui: bool, paste: bool) {
    let daily = env::args().nth(1).as_deref() == Some("--daily");
    let large = env::args().any(|a| a == "--large");
    let faults = env::args().any(|a| a == "--faults");
    let me = env::current_exe().unwrap();
    let tmp = tempfile::tempdir_in(me.parent().unwrap()).unwrap();
    let dir = tmp.path();
    let host = dir.join("session-host.exe");
    let ui = dir.join("desktop.exe");
    fs::copy(env!("CARGO_BIN_EXE_session-host"), &host).unwrap();
    if daily {
        fs::copy(env::args().nth(2).expect("--daily <probe>"), &ui).unwrap();
        fs::create_dir(dir.join("local")).unwrap();
        fs::write(dir.join("local").join("测试 文件"), vec![7; 4 << 20]).unwrap();
    } else {
        fs::copy(me, &ui).unwrap();
    }
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let pin = key.public_key().fingerprint(HashAlg::Sha256).to_string();
    let mut config = server::Config::default();
    config.keys.push(key);
    let config = Arc::new(config);
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let secret = format!("{:032x}", rand::random::<u128>());
    let mut child = Command::new(host)
        .arg("--console")
        .current_dir(dir)
        .env("APPDATA", dir)
        .env("LOCALAPPDATA", dir)
        .env(
            "EC_TRANSFER",
            if env::args().any(|a| a == "--transfer") {
                "yes"
            } else {
                "no"
            },
        )
        .env("EC_DAILY", if daily { "yes" } else { "no" })
        .env("EC_FAULTS", if faults { "yes" } else { "no" })
        .env("EC_LARGE", if large { "yes" } else { "no" })
        .env("EC_PIN", pin)
        .env("EC_PORT", listener.local_addr().unwrap().port().to_string())
        .env("EC_FIXTURE", &secret)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut console = child.stdin.take().unwrap();
    let mut servers = vec![];
    for id in 1..=if daily { 2 } else { COUNT } {
        let (socket, _) = tokio::select! {
            result=listener.accept()=>result.unwrap(),
            _=child.wait()=>panic!("desktop ended before SSH login")
        };
        let received = Arc::new(Mutex::new(Vec::new()));
        let root = dir.join(format!("remote-{id}"));
        fs::create_dir(&root).unwrap();
        if daily {
            fs::create_dir(root.join("slow")).unwrap();
        }
        fs::write(root.join(format!("文件 {id}.txt")), b"123").unwrap();
        let (socket, cut) = if faults && id == COUNT {
            let stream = socket.into_std().unwrap();
            let cut = Arc::new(stream.try_clone().unwrap());
            (tokio::net::TcpStream::from_std(stream).unwrap(), Some(cut))
        } else {
            (socket, None)
        };
        let echo = Echo {
            root,
            cut,
            shell: None,
            channels: Default::default(),
            id,
            secret: secret.clone(),
            received: received.clone(),
        };
        let stream = server::run_stream(config.clone(), socket, echo)
            .await
            .unwrap();
        servers.push((id, received, tokio::spawn(stream)));
    }
    drop(listener);
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut report = vec![];
    reader.read_until(b'>', &mut report).await.unwrap();
    let line = String::from_utf8(report).unwrap();
    if !daily {
        let metrics = line
            .lines()
            .find(|s| s.starts_with("roundtrip:"))
            .expect("first peer failed");
        println!("{metrics}");
    } else {
        assert!(
            dir.join("detached").is_file(),
            "client did not detach during transfer"
        );
    }
    if gui {
        // Optional manual working-set sample. Close only this test window, retaining sessions.
        let desktop = env::args().nth(2).expect("--gui <desktop.exe>");
        fs::copy(desktop, &ui).unwrap();
        println!("sample: host PID {}", child.id().unwrap());
    }
    sleep(Duration::from_millis(300)).await;
    console.write_all(b"\n").await.unwrap();
    if gui {
        let mut prompt = vec![];
        reader.read_until(b'>', &mut prompt).await.unwrap();
        console.write_all(b"q\n").await.unwrap();
    }
    drop(console);
    assert!(child.wait().await.unwrap().success());
    for (id, received, server) in servers {
        let _ = timeout(Duration::from_secs(4), server)
            .await
            .expect("transport not released")
            .unwrap();
        if daily {
            assert_eq!(*received.lock().unwrap(), vec![format!("daily-{id}")]);
            continue;
        }
        let mut expected: Vec<_> = (0..5).map(|n| format!("tab-{id:02}-{n}")).collect();
        if paste && id == COUNT {
            expected.push("single-line".into());
        }
        if large && id == 3 {
            expected.push("during-upload".into());
        }
        if faults && id == 9 {
            expected.push("after-cut".into());
        }
        if !faults && !large && !gui && id != 4 {
            expected.push(if id == 7 {
                "disconnect".to_string()
            } else {
                format!("again-{id:02}")
            });
        }
        assert_eq!(*received.lock().unwrap(), expected);
    }
    if daily {
        assert!(fs::read(dir.join("remote-2/slow").join("测试 文件")).unwrap() == vec![7; 4 << 20]);
        assert!(!dir.join("remote-1").join("测试 文件").exists());
        assert!(line.ends_with('>'));
        let mut tail = String::new();
        tokio::io::AsyncReadExt::read_to_string(&mut reader, &mut tail)
            .await
            .unwrap();
        assert!(!tail.contains('>'), "host did not receive explicit End");
        println!(
            "PASS: GPUI login, favorite, two shells, SFTP, process replacement, verification and exit"
        );
        return;
    }
    if faults {
        assert!(dir.join("faults-verified").is_file());
        println!(
            "PASS: canceled both ways, retried, tested denied, full and TCP cut; originals intact"
        );
    }
    if large {
        assert!(dir.join("large-verified").is_file());
        println!(
            "PASS: 1 GiB each way, byte equality, switched tab and replaced desktop during upload"
        );
    }
    if env::args().any(|a| a == "--transfer") {
        assert!(dir.join("transfer-verified").is_file());
        println!("PASS: real SFTP uploads, downloads, conflict refusal and atomic overwrite");
    }
    println!("PASS: ten SSH sessions, exact per-transport byte sequences, clean release");
}

async fn event(p: &mut NamedPipeClient) -> Update {
    loop {
        let update = receive(p).await.unwrap();
        if !matches!(update, Update::Frame(..)) {
            return update;
        }
    }
}
async fn mark(p: &mut NamedPipeClient, id: u64, marker: String) {
    send(p, &Request::Select(id)).await.unwrap();
    // Simulate delayed input from a stale tab in the same request burst.
    send(
        p,
        &Request::Key(id % COUNT + 1, Input::Text("stale".into())),
    )
    .await
    .unwrap();
    send(p, &Request::Key(id, Input::Text(marker.clone())))
        .await
        .unwrap();
    assert!(matches!(event(p).await,Update::Layout(_,Some(active)) if active==id));
    loop {
        let Update::Frame(active, f) = receive(p).await.unwrap() else {
            panic!("missing frame")
        };
        assert_eq!(active, id);
        if !f.lines[1].is_empty() {
            assert!(f.lines[1].starts_with(&format!("stream-{id:02}:")))
        }
        if f.lines[0] == marker && !f.lines[1].is_empty() {
            return;
        }
    }
}
async fn peer(pid: u32) {
    pipe::verify_host_image(pid).unwrap();
    let mut p = pipe::connect(pid).unwrap();
    let first = event(&mut p).await;
    if matches!(first, Update::Form(None)) {
        for id in 1..=COUNT {
            if id > 1 {
                send(&mut p, &Request::New).await.unwrap();
                assert!(matches!(event(&mut p).await, Update::Layout(_, None)));
                assert!(matches!(event(&mut p).await, Update::Form(None)));
            }
            let target = Target {
                host: Ipv4Addr::LOCALHOST.to_string(),
                port: env::var("EC_PORT").unwrap().parse().unwrap(),
                user: format!("test-{id}"),
                pin: env::var("EC_PIN").unwrap(),
            };
            send(
                &mut p,
                &Request::Connect(Connection {
                    target,
                    identity: Some(id as i64),
                    profile: None,
                }),
            )
            .await
            .unwrap();
            assert!(matches!(event(&mut p).await, Update::Password));
            send(
                &mut p,
                &Request::Authenticate(Credential::Password(env::var("EC_FIXTURE").unwrap())),
            )
            .await
            .unwrap();
            assert!(
                matches!(event(&mut p).await,Update::Layout(tabs,Some(active)) if active==id && tabs.len()==id as usize)
            );
        }
        check_folders(&mut p).await;
        let mut times = vec![];
        for n in 0..5 {
            for id in 1..=COUNT {
                let start = Instant::now();
                mark(&mut p, id, format!("tab-{id:02}-{n}")).await;
                times.push(start.elapsed().as_micros());
            }
        }
        times.sort();
        println!(
            "roundtrip: 50 samples, median={} us p95={} us max={} us",
            times[24], times[47], times[49]
        );
        if env::var("EC_LARGE").unwrap() == "yes" {
            large::start(&mut p).await;
        }
        return;
    }
    if env::var("EC_LARGE").unwrap() == "yes" {
        return large::finish(&mut p, first).await;
    }
    let Update::Layout(tabs, Some(COUNT)) = first else {
        panic!("layout not restored")
    };
    assert_eq!(tabs.len(), COUNT as usize);
    for (n, tab) in tabs.iter().enumerate() {
        assert_eq!(tab.id, n as u64 + 1);
        assert!(tab.online && tab.connection.as_ref().unwrap().identity == Some(tab.id as i64));
    }
    assert!(
        matches!(receive(&mut p).await.unwrap(),Update::Frame(COUNT,f) if f.lines[0]=="tab-10-4")
    );
    if env::var("EC_FAULTS").unwrap() == "yes" {
        return faults::run(&mut p).await;
    }
    if env::var("EC_TRANSFER").unwrap() == "yes" {
        roundtrip(&mut p).await;
    }
    send(&mut p, &Request::Close(4)).await.unwrap();
    assert!(
        matches!(event(&mut p).await,Update::Layout(tabs,Some(COUNT)) if tabs.len()==9 && !tabs.iter().any(|t|t.id==4))
    );
    send(&mut p, &Request::Select(7)).await.unwrap();
    assert!(matches!(event(&mut p).await, Update::Layout(_, Some(7))));
    send(&mut p, &Request::Key(7, Input::Text("disconnect".into())))
        .await
        .unwrap();
    assert!(matches!(event(&mut p).await, Update::Disconnected(7)));
    send(&mut p, &Request::Key(7, Input::Text("late".into())))
        .await
        .unwrap();
    for id in (1..=COUNT).filter(|i| *i != 4 && *i != 7) {
        mark(&mut p, id, format!("again-{id:02}")).await;
    }
    send(&mut p, &Request::End).await.unwrap();
    while let Ok(Update::Frame(..)) = receive(&mut p).await {}
}

async fn check_folders(p: &mut NamedPipeClient) {
    use protocol::files::{Browse, Side};
    let local = env::current_dir().unwrap().join("local");
    fs::create_dir(&local).unwrap();
    for (ticket, side, path, create) in [
        (1, Side::Local, local.to_str().unwrap(), Some("本机 目录")),
        (2, Side::Remote, ".", Some("远程 目录")),
        (3, Side::Remote, "/远程 目录", None),
        (4, Side::Remote, "/", None),
    ] {
        send(
            p,
            &Request::Browse(
                COUNT,
                Browse {
                    ticket,
                    side,
                    path: path.into(),
                    create: create.map(str::to_owned),
                },
            ),
        )
        .await
        .unwrap();
        let Update::Folder(COUNT, ack, from, result) = event(p).await else {
            panic!("no folder response")
        };
        assert!(ticket == ack && side == from);
        let folder = result.unwrap();
        if let Some(dir) = create {
            assert!(folder.entries.iter().any(|e| e.dir && e.name == dir))
        }
        if ticket == 3 {
            assert!(folder.entries.is_empty())
        }
        if ticket == 4 {
            assert_eq!(folder.path, "/");
            assert!(
                folder
                    .entries
                    .iter()
                    .any(|e| !e.dir && e.name == format!("文件 {COUNT}.txt") && e.size == 3)
            )
        }
    }
}

async fn roundtrip(p: &mut NamedPipeClient) {
    use protocol::files::{Plan, Problem, Side, State};
    let dir = env::current_dir().unwrap();
    let local = dir.join("local");
    let remote = dir.join(format!("remote-{COUNT}"));
    let mut id = 0;
    for (name, bytes) in [
        ("空 文件", vec![]),
        (
            "数据 文件.bin",
            (0..512 * 1024).map(|i| (i % 251) as u8).collect(),
        ),
    ] {
        let src = local.join(name);
        let dst = remote.join(name);
        fs::write(&src, &bytes).unwrap();
        for (from, overwrite, expected) in [
            (Side::Local, false, State::Done),
            (Side::Local, false, State::Failed(Problem::Exists)),
            (Side::Local, true, State::Done),
            (Side::Remote, false, State::Failed(Problem::Exists)),
            (Side::Remote, true, State::Done),
            (Side::Remote, false, State::Done),
        ] {
            if from == Side::Local && overwrite {
                fs::write(&dst, b"old").unwrap();
            }
            if from == Side::Remote && !overwrite && expected == State::Done {
                fs::remove_file(&src).unwrap();
            }
            if from == Side::Remote && expected != State::Done {
                fs::write(&src, b"original").unwrap();
            }
            let plan = Plan {
                from,
                local: local.to_str().unwrap().into(),
                remote: "/".into(),
                name: name.into(),
            };
            id += 1;
            send(p, &Request::Transfer(COUNT, plan, overwrite))
                .await
                .unwrap();
            loop {
                let Update::Transfers(tasks) = event(p).await else {
                    panic!("missing queue")
                };
                let Some(job) = tasks.iter().find(|t| t.id == id) else {
                    continue;
                };
                assert_eq!(job.session, COUNT);
                if !job.state.active() {
                    assert_eq!(job.state, expected);
                    if expected == State::Done {
                        assert_eq!(
                            (job.bytes, job.total),
                            (bytes.len() as u64, bytes.len() as u64)
                        );
                    }
                    break;
                }
            }
            assert!(fs::read(&dst).unwrap() == bytes);
            if expected == State::Failed(Problem::Exists) && from == Side::Remote {
                assert_eq!(fs::read(&src).unwrap(), b"original");
            } else {
                assert!(fs::read(&src).unwrap() == bytes)
            }
        }
    }
    assert!(
        fs::read_dir(&remote).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".part"))
    );
    fs::write(dir.join("transfer-verified"), b"ok").unwrap();
}
