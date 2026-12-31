//! Opt-in test: --bash <Git-for-Windows bash.exe> [--soak] [--key]. No user SSH configuration.
#[path = "loopback/server.rs"]
mod fixture;
use fixture::Fixture;
use protocol::{Direction, Input, Request, Size, Target, Update, pipe, receive, send};
use russh::keys::{Algorithm, HashAlg, PrivateKey};
use std::{
    env, fs,
    net::Ipv4Addr,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, windows::named_pipe::NamedPipeClient},
    process::Command,
    time::{sleep, timeout},
};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut args = env::args().skip(1);
    let Some(arg) = args.next() else {
        println!("SKIP: supply --bash <Git Bash executable> for the isolated SSH test");
        return;
    };
    if let Ok(pid) = arg.parse::<u32>() {
        return timeout(Duration::from_secs(22), peer(pid))
            .await
            .expect("peer timeout");
    }
    if arg != "--bash" {
        return;
    }
    let bash = PathBuf::from(args.next().expect("absolute Git Bash path"));
    assert!(bash.is_absolute() && bash.is_file());
    let opts: Vec<_> = args.collect();
    let soak = opts.iter().any(|arg| arg == "--soak");
    let use_key = opts.iter().any(|arg| arg == "--key");
    timeout(Duration::from_secs(285), run(bash, soak, use_key))
        .await
        .expect("SSH test timeout");
}

async fn run(bash: PathBuf, soak: bool, use_key: bool) {
    let me = env::current_exe().unwrap();
    let temp = tempfile::tempdir_in(me.parent().unwrap()).unwrap();
    let dir = temp.path();
    fs::write(
        dir.join("fixture.sh"),
        include_bytes!("loopback/fixture.sh"),
    )
    .unwrap();
    let host = dir.join("session-host.exe");
    fs::copy(env!("CARGO_BIN_EXE_session-host"), &host).unwrap();
    fs::copy(me, dir.join("desktop.exe")).unwrap();

    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let pin = key.public_key().fingerprint(HashAlg::Sha256).to_string();
    let mut config = russh::server::Config::default();
    config.keys.push(key);
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let secret = format!("{:032x}", rand::random::<u128>());
    let inputs = Arc::new(AtomicUsize::new(0));
    let public_key = use_key.then(|| {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let locked = key
            .encrypt(&mut rand::rng(), &secret)
            .unwrap()
            .to_openssh(russh::keys::ssh_key::LineEnding::LF)
            .unwrap();
        fs::write(dir.join("fixture.key"), locked.as_bytes()).unwrap();
        key.public_key().clone()
    });
    let fixture = Fixture {
        public_key,
        dir: dir.into(),
        bash,
        secret: secret.clone(),
        authenticated: false,
        events: None,
        inputs: inputs.clone(),
    };
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        drop(listener); // No second connection possible, including during reattachment.
        let session = russh::server::run_stream(Arc::new(config), socket, fixture)
            .await
            .unwrap();
        let _ = session.await;
    });

    let rounds = if soak { 20 } else { 2 };
    let mut host = Command::new(host)
        .arg("--console")
        .current_dir(dir)
        .env("EC_PORT", port.to_string())
        .env("EC_KEY", if use_key { "yes" } else { "no" })
        .env("EC_PIN", &pin)
        .env("EC_FIXTURE", &secret)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut out = BufReader::new(host.stdout.take().unwrap());
    let mut identity = None;
    let mut last = 0;
    for i in 0..=rounds {
        let mut buf = Vec::new();
        out.read_until(b'>', &mut buf).await.unwrap();
        let report = String::from_utf8_lossy(&buf);
        assert!(!report.contains(&secret));
        let line = report
            .lines()
            .find_map(|s| s.trim_start().strip_prefix("EC_COUNT:"))
            .expect("missing peer report");
        let (ids, n) = line.rsplit_once(':').unwrap();
        assert_eq!(identity.get_or_insert_with(|| ids.to_owned()), ids);
        let count: u32 = n.parse().unwrap();
        assert!(count > last, "counter did not advance");
        last = count;
        println!("verified {i}/{rounds}: same shell and task, count={count}");
        if i < rounds {
            assert!(report.ends_with('>'));
            sleep(Duration::from_secs(if soak { 10 } else { 2 })).await;
            host.stdin.as_mut().unwrap().write_all(b"\n").await.unwrap();
        }
    }
    host.stdin
        .as_mut()
        .unwrap()
        .write_all(b"q\n")
        .await
        .unwrap();
    let status = host.wait().await.unwrap();
    let mut tail = Vec::new();
    out.read_to_end(&mut tail).await.unwrap();
    host.stderr
        .take()
        .unwrap()
        .read_to_end(&mut tail)
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&tail).contains(&secret));
    assert!(status.success());
    // The application added no profile, log or credential files.
    assert_eq!(fs::read_dir(dir).unwrap().count(), 3 + usize::from(use_key));
    timeout(Duration::from_secs(5), server)
        .await
        .expect("SSH not released")
        .unwrap();
    assert_eq!(inputs.load(Ordering::SeqCst), 8);
    println!("PASS: {rounds} SSH reattachments, one connection, PTY and Vim, clean exit");
}

async fn key(p: &mut NamedPipeClient, k: Input) {
    send(p, &Request::Key(1, k)).await.unwrap();
}
async fn text(p: &mut NamedPipeClient, t: &str) {
    key(p, Input::Text(t.into())).await;
}
async fn event(p: &mut NamedPipeClient) -> Update {
    loop {
        match receive(p).await.unwrap() {
            Update::Transfers(_) | Update::Tunnels(_) => continue,
            other => return other,
        }
    }
}

async fn frame(p: &mut NamedPipeClient, needle: &str) -> String {
    loop {
        let Update::Frame(1, f) = event(p).await else {
            panic!("not connected")
        };
        if let Some(line) = f.lines.iter().rev().find(|s| s.contains(needle)) {
            return line.clone();
        }
    }
}

async fn peer(pid: u32) {
    assert_eq!(env::args().count(), 2); // only the host PID, no password argument
    pipe::verify_host_image(pid).unwrap();
    let mut p = pipe::connect(pid).unwrap();
    let first = event(&mut p).await;
    let initial = matches!(first, Update::Form(None));
    let line = if initial {
        let target = Target {
            host: Ipv4Addr::LOCALHOST.to_string(),
            port: env::var("EC_PORT").unwrap().parse().unwrap(),
            user: "fixture".into(),
            pin: String::new(),
        };
        send(
            &mut p,
            &Request::Connect(protocol::Connection {
                target,
                identity: None,
                profile: None,
                jump: None,
            }),
        )
        .await
        .unwrap();
        let Update::HostKey {
            target,
            jump: false,
        } = event(&mut p).await
        else {
            panic!("missing first-contact host key");
        };
        assert_eq!(target.pin, env::var("EC_PIN").unwrap());
        send(
            &mut p,
            &Request::TrustHost {
                target,
                jump: false,
            },
        )
        .await
        .unwrap();
        assert!(matches!(event(&mut p).await, Update::Password));
        let value = env::var("EC_FIXTURE").unwrap();
        let credential = if env::var("EC_KEY").unwrap() == "yes" {
            protocol::Credential::EncryptedKey {
                path: env::current_dir()
                    .unwrap()
                    .join("fixture.key")
                    .to_str()
                    .unwrap()
                    .into(),
                passphrase: value,
            }
        } else {
            protocol::Credential::Password(value)
        };
        send(&mut p, &Request::Authenticate(credential))
            .await
            .unwrap();
        let Update::Layout(tabs, Some(1)) = event(&mut p).await else {
            panic!("no SSH session")
        };
        assert_eq!(tabs.len(), 1);
        assert!(tabs[0].online);
        assert_eq!(
            tabs[0].connection.as_ref().unwrap().target.pin,
            env::var("EC_PIN").unwrap()
        );
        frame(&mut p, "EC_READY").await;
        key(&mut p, Input::Resize(Size { cols: 89, rows: 26 })).await;
        text(&mut p, "ab中文x").await;
        text(&mut p, "\x7f").await;
        text(&mut p, "\r").await;
        let echo = frame(&mut p, "EC_ECHO:").await;
        assert!(
            echo.ends_with("ab中文"),
            "incorrect UTF-8 echo or backspace"
        );
        text(&mut p, "\r").await;
        frame(&mut p, "EC_VIM").await;
        key(&mut p, Input::Arrow(Direction::Right)).await;
        text(&mut p, "iZ").await;
        frame(&mut p, "EZC_VIM").await;
        text(&mut p, "\x03").await;
        // Vim may discard queued keys on interrupt. Wait until normal mode has redrawn.
        loop {
            let Update::Frame(1, f) = event(&mut p).await else {
                panic!("Vim disconnected")
            };
            if f.cursor == Some((1, 0)) && f.lines[0].starts_with("EZC_VIM") {
                break;
            }
        }
        text(&mut p, ":q!\r").await;
        frame(&mut p, "EC_COUNT:").await
    } else {
        let Update::Layout(tabs, Some(1)) = first else {
            panic!("missing restored layout")
        };
        assert_eq!(tabs.len(), 1);
        assert!(tabs[0].online);
        let Update::Frame(1, f) = event(&mut p).await else {
            panic!("relogin requested")
        };
        assert_eq!(f.size, Size { cols: 89, rows: 26 });
        f.lines
            .into_iter()
            .rev()
            .find(|s| s.starts_with("EC_COUNT:"))
            .expect("counter missing from restored screen")
    };
    println!("{}", line.trim());
    if !initial {
        std::process::exit(0);
    } // Drop the process without a pipe handshake.
}
