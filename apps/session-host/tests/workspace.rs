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
                files: Default::default(),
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
        if !matches!(update, Update::Frame(..) | Update::Tunnels(_)) {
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
        let data = receive(p).await.unwrap();
        if matches!(data, Update::Tunnels(_)) {
            continue;
        }
        let Update::Frame(active, f) = data else {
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
                    jump: None,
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
        (2, Side::Remote, "/", Some("远程 目录")),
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
                    action: create.map(|n| protocol::files::FolderAction::NewFolder(n.to_owned())),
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
    use protocol::files::{FileItem, FolderAction::*, Problem};
    for (action, expected) in [
        (NewFile("draft.part".into()), None),
        (NewFile("draft.part".into()), Some(Problem::Exists)),
        (
            Permissions {
                items: vec![FileItem {
                    name: "draft.part".into(),
                    dir: false,
                }],
                recursive: false,
                mode: 0o640,
            },
            None,
        ),
        (
            Permissions {
                items: vec![FileItem {
                    name: "draft.part".into(),
                    dir: false,
                }],
                recursive: false,
                mode: 0o7777,
            },
            Some(Problem::Invalid),
        ),
        (
            Rename {
                name: "draft.part".into(),
                new_name: "renamed.part".into(),
                dir: false,
            },
            None,
        ),
        (
            Delete(vec![FileItem {
                name: "renamed.part".into(),
                dir: true,
            }]),
            Some(Problem::Changed),
        ),
        (
            Delete(vec![FileItem {
                name: "renamed.part".into(),
                dir: false,
            }]),
            None,
        ),
        (NewFile("../escape".into()), Some(Problem::Invalid)),
        (NewFolder("empty".into()), None),
        (
            Rename {
                name: "empty".into(),
                dir: true,
                new_name: "empty2".into(),
            },
            None,
        ),
        (
            Delete(vec![FileItem {
                name: "empty2".into(),
                dir: true,
            }]),
            None,
        ),
    ] {
        send(
            p,
            &Request::Browse(
                COUNT,
                Browse {
                    ticket: 5,
                    side: Side::Remote,
                    path: "/".into(),
                    action: Some(action),
                },
            ),
        )
        .await
        .unwrap();
        let Update::Folder(COUNT, 5, Side::Remote, result) = event(p).await else {
            panic!("folder event")
        };
        assert_eq!(result.err(), expected);
    }
    let root = env::current_dir().unwrap().join(format!("remote-{COUNT}"));
    let tree = root.join("待复制");
    fs::create_dir_all(tree.join("空目录")).unwrap();
    fs::write(tree.join("nested.part"), b"nested").unwrap();
    fs::write(root.join("second.part"), b"two").unwrap();
    fs::create_dir(root.join("target")).unwrap();
    fs::create_dir(root.join("conflict")).unwrap();
    fs::write(root.join("conflict/second.part"), b"existing").unwrap();
    let items = vec![
        FileItem {
            name: "待复制".into(),
            dir: true,
        },
        FileItem {
            name: "second.part".into(),
            dir: false,
        },
    ];
    let paste = |source: &str, cut| Paste {
        source: source.into(),
        items: items.clone(),
        cut,
    };
    let target = root.join("target");
    let moved = root.join("远程 目录");
    for (ticket, path, action, error) in [
        (6, "/待复制", paste("/", false), Some(Problem::IntoSelf)),
        (12, "/", paste("/", true), Some(Problem::IntoSelf)),
        (13, "/conflict", paste("/", true), Some(Problem::Exists)),
        (7, "/target", paste("/", false), None),
        (8, "/target", paste("/", true), Some(Problem::Exists)),
        (9, "/远程 目录", paste("/target", true), None),
        (10, "/远程 目录", Delete(items.clone()), None),
        (
            11,
            "/",
            Delete(vec![
                items[1].clone(),
                FileItem {
                    name: "../outside".into(),
                    dir: false,
                },
            ]),
            Some(Problem::Invalid),
        ),
    ] {
        send(
            p,
            &Request::Browse(
                COUNT,
                Browse {
                    ticket,
                    side: Side::Remote,
                    path: path.into(),
                    action: Some(action),
                },
            ),
        )
        .await
        .unwrap();
        let Update::Folder(COUNT, ack, Side::Remote, result) = event(p).await else {
            panic!("batch response")
        };
        assert_eq!(ack, ticket);
        assert_eq!(result.err(), error);
        assert_eq!(fs::read(tree.join("nested.part")).unwrap(), b"nested");
        assert!(root.join("second.part").is_file());
        if matches!(ticket, 7..=9) {
            let dest = if ticket == 9 { &moved } else { &target };
            assert!(dest.join("待复制/空目录").is_dir());
            assert_eq!(
                fs::read(dest.join("待复制/nested.part")).unwrap(),
                b"nested"
            );
            assert_eq!(fs::read(dest.join("second.part")).unwrap(), b"two");
        }
    }
    assert_eq!(
        fs::read(root.join("conflict/second.part")).unwrap(),
        b"existing"
    );
    assert!(!root.join("conflict/待复制").exists());
    assert_eq!(fs::read_dir(target).unwrap().count(), 0);
    assert_eq!(fs::read_dir(moved).unwrap().count(), 0);
    fs::remove_file(root.join("second.part")).unwrap();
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
                options: Default::default(),
                dir: false,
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
    let tree = local.join("测试目录");
    fs::create_dir_all(tree.join("子目录").join("空目录")).unwrap();
    fs::write(tree.join("子目录").join("文件.txt"), b"hello").unwrap();
    let download = local.join("download");
    fs::create_dir(&download).unwrap();
    for (from, parent, expected) in [
        (Side::Local, &local, State::Done),
        (Side::Local, &local, State::Failed(Problem::FolderExists)),
        (Side::Remote, &download, State::Done),
    ] {
        id += 1;
        let plan = Plan {
            options: Default::default(),
            dir: true,
            from,
            local: parent.to_str().unwrap().into(),
            remote: "/".into(),
            name: "测试目录".into(),
        };
        send(p, &Request::Transfer(COUNT, plan, false))
            .await
            .unwrap();
        loop {
            let Update::Transfers(jobs) = event(p).await else {
                panic!("missing directory transfer")
            };
            if let Some(job) = jobs.iter().find(|job| job.id == id && !job.state.active()) {
                assert_eq!(job.state, expected);
                if expected == State::Done {
                    assert_eq!(job.bytes, 5);
                }
                break;
            }
        }
    }
    let nested = download.join("测试目录").join("子目录");
    assert!(nested.join("空目录").is_dir());
    assert_eq!(fs::read(nested.join("文件.txt")).unwrap(), b"hello");
    extra_actions(p, &remote).await;
    extra_transfers(p, &mut id, &local, &remote).await;
    fs::write(dir.join("transfer-verified"), b"ok").unwrap();
}

async fn extra_actions(p: &mut NamedPipeClient, root: &std::path::Path) {
    use protocol::files::{Browse, FileItem, FolderAction::*, Problem, Side};
    let tree = FileItem {
        name: "待复制".into(),
        dir: true,
    };
    let mut actions = vec![(
        Permissions {
            items: vec![tree.clone()],
            mode: 0o750,
            recursive: true,
        },
        None,
    )];
    for ext in ["zip", "tar", "tar.gz"] {
        let name = format!("归档.{ext}");
        actions.push((
            Pack {
                items: vec![tree.clone()],
                name: name.clone(),
            },
            None,
        ));
        actions.push((
            Extract {
                archive: name,
                name: format!("解压-{ext}"),
            },
            None,
        ));
    }
    let items = vec![
        FileItem {
            name: "a.md".into(),
            dir: false,
        },
        FileItem {
            name: "b.md".into(),
            dir: false,
        },
    ];
    for item in &items {
        fs::write(root.join(&item.name), item.name.as_bytes()).unwrap();
    }
    actions.push((
        BatchRename {
            items: items.clone(),
            pattern: "same.md".into(),
        },
        Some(Problem::Exists),
    ));
    actions.push((
        BatchRename {
            items,
            pattern: "新-{n}-{name}{ext}".into(),
        },
        None,
    ));
    for (action, expected) in actions {
        send(
            p,
            &Request::Browse(
                COUNT,
                Browse {
                    ticket: 88,
                    side: Side::Remote,
                    path: "/".into(),
                    action: Some(action),
                },
            ),
        )
        .await
        .unwrap();
        let Update::Folder(COUNT, 88, Side::Remote, result) = event(p).await else {
            panic!("expected folder response")
        };
        assert_eq!(result.err(), expected);
    }
    for name in [
        "mode-_待复制",
        "mode-_待复制_空目录",
        "mode-_待复制_nested.part",
    ] {
        assert!(root.join(name).is_file());
    }
    for ext in ["zip", "tar", "tar.gz"] {
        let dir = root.join(format!("解压-{ext}/待复制"));
        assert_eq!(fs::read(dir.join("nested.part")).unwrap(), b"nested");
        assert!(dir.join("空目录").is_dir());
    }
    assert_eq!(fs::read(root.join("新-1-a.md")).unwrap(), b"a.md");
    assert_eq!(fs::read(root.join("新-2-b.md")).unwrap(), b"b.md");
    eprintln!("PASS: permissions, batch rename, ZIP/TAR/TAR.GZ round trips");
}

async fn extra_transfers(
    p: &mut NamedPipeClient,
    id: &mut u64,
    local: &std::path::Path,
    remote: &std::path::Path,
) {
    use protocol::files::{Conflict, Plan, Side, State, Transfer};
    async fn run(p: &mut NamedPipeClient, id: &mut u64, plan: Plan) -> Transfer {
        let pause = plan.remote == "/slow";
        *id += 1;
        send(p, &Request::Transfer(COUNT, plan, false))
            .await
            .unwrap();
        let mut paused = 0;
        loop {
            let Update::Transfers(jobs) = event(p).await else {
                panic!("unexpected transfer result")
            };
            let Some(t) = jobs.into_iter().find(|t| t.id == *id) else {
                continue;
            };
            if pause && paused == 0 && t.state == State::Running && t.bytes > 0 {
                send(p, &Request::PauseTransfer(*id, true)).await.unwrap();
                paused = 1;
            } else if paused == 1 && t.state == State::Paused {
                sleep(Duration::from_millis(250)).await;
                send(p, &Request::PauseTransfer(*id, false)).await.unwrap();
                paused = 2;
            }
            if !t.state.active() {
                if pause {
                    assert_eq!(paused, 2);
                }
                return t;
            }
        }
    }
    let mut plan = Plan {
        options: Default::default(),
        name: "测试目录".into(),
        local: local.to_str().unwrap().into(),
        remote: "/".into(),
        dir: true,
        from: Side::Local,
    };
    plan.options.conflict = Conflict::Skip;
    assert_eq!(run(p, id, plan.clone()).await.state, State::Skipped);
    fs::write(local.join("测试目录/子目录/文件.txt"), b"new").unwrap();
    fs::write(remote.join("测试目录/保留.txt"), b"untouched").unwrap();
    plan.options.merge = true;
    plan.options.conflict = Conflict::KeepBoth;
    assert_eq!(run(p, id, plan.clone()).await.state, State::Done);
    assert_eq!(
        fs::read(remote.join("测试目录/子目录/文件 (1).txt")).unwrap(),
        b"new"
    );
    assert_eq!(
        fs::read(remote.join("测试目录/子目录/文件.txt")).unwrap(),
        b"hello"
    );
    plan.options.conflict = Conflict::Replace;
    assert_eq!(run(p, id, plan.clone()).await.state, State::Done);
    assert_eq!(
        fs::read(remote.join("测试目录/子目录/文件.txt")).unwrap(),
        b"new"
    );
    assert_eq!(
        fs::read(remote.join("测试目录/保留.txt")).unwrap(),
        b"untouched"
    );
    let mut relay = plan.clone();
    relay.options = Default::default();
    relay.options.peer = Some(9);
    relay.from = Side::Remote;
    relay.local = "/".into();
    assert_eq!(run(p, id, relay).await.state, State::Done);
    let other = env::current_dir().unwrap().join("remote-9/测试目录/子目录");
    assert_eq!(fs::read(other.join("文件.txt")).unwrap(), b"new");
    assert!(other.join("空目录").is_dir());
    eprintln!("PASS: merge, skip, keep both, replace, relay 10 -> 9");
    let data: Vec<u8> = (0..2 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
    fs::write(local.join("resume.bin"), &data).unwrap();
    fs::create_dir(remote.join("slow")).unwrap();
    fs::create_dir(remote.join("resume")).unwrap();
    plan.options = Default::default();
    plan.name = "resume.bin".into();
    plan.dir = false;
    plan.remote = "/slow".into();
    assert_eq!(run(p, id, plan.clone()).await.state, State::Done);
    assert_eq!(fs::read(remote.join("slow/resume.bin")).unwrap(), data);
    // With all four streaming slots paused, a fifth transfer must still complete.
    let first = *id + 1;
    for n in 0..4 {
        let mut task = plan.clone();
        task.name = format!("paused-{n}.bin");
        fs::write(local.join(&task.name), &data).unwrap();
        *id += 1;
        send(p, &Request::Transfer(COUNT, task, false))
            .await
            .unwrap();
    }
    let mut requested = [false; 4];
    loop {
        let Update::Transfers(jobs) = event(p).await else {
            panic!("paused batch")
        };
        let mut paused = 0;
        for job in jobs.iter().filter(|t| t.id >= first) {
            let n = (job.id - first) as usize;
            assert!(job.state.active());
            if job.state == State::Running && !requested[n] {
                requested[n] = true;
                send(p, &Request::PauseTransfer(job.id, true))
                    .await
                    .unwrap();
            }
            if job.state == State::Paused {
                paused += 1;
            }
        }
        if paused == 4 {
            break;
        }
    }
    let mut fifth = plan.clone();
    fifth.name = "fifth.txt".into();
    fifth.remote = "/".into();
    fs::write(local.join("fifth.txt"), b"next").unwrap();
    let fifth = timeout(Duration::from_secs(8), run(p, id, fifth))
        .await
        .expect("paused tasks blocked the queue");
    assert_eq!(fifth.state, State::Done);
    assert_eq!(fs::read(remote.join("fifth.txt")).unwrap(), b"next");
    for paused in first..first + 4 {
        send(p, &Request::CancelTransfer(paused)).await.unwrap();
    }
    loop {
        let Update::Transfers(jobs) = event(p).await else {
            panic!("cancel paused")
        };
        if jobs
            .iter()
            .filter(|t| {
                (first..first + 4).contains(&t.id)
                    && t.state == State::Failed(protocol::files::Problem::Canceled)
            })
            .count()
            == 4
        {
            break;
        }
    }
    assert_eq!(fs::read_dir(remote.join("slow")).unwrap().count(), 1);
    eprintln!(
        "PASS: four paused tasks released slots; fifth completed; canceled partial files cleaned up"
    );
    for from in [Side::Local, Side::Remote] {
        if from == Side::Remote {
            fs::remove_file(local.join("resume.bin")).unwrap();
        }
        plan.remote = "/resume".into();
        plan.from = from;
        plan.options.resume = None;
        fs::write(remote.join("interrupt"), b"1").unwrap();
        let failed = run(p, id, plan.clone()).await;
        assert!(
            failed.resumable,
            "not resumable: {:?}, {} bytes",
            failed.state, failed.bytes
        );
        fs::remove_file(remote.join("interrupt")).unwrap();
        fs::write(remote.join("resume-only"), b"1").unwrap();
        plan.options.resume = Some(failed.id);
        let done = run(p, id, plan.clone()).await;
        assert_eq!(done.state, State::Done);
        assert_eq!(done.bytes, data.len() as u64);
        fs::remove_file(remote.join("resume-only")).unwrap();
        assert_eq!(fs::read(remote.join("resume/resume.bin")).unwrap(), data);
        assert_eq!(fs::read(local.join("resume.bin")).unwrap(), data);
    }
    eprintln!("PASS: pause, continue, interrupted upload and download resume at nonzero offsets");
}
