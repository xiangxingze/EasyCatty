//! Run with: cargo run --offline --locked -p session-host --example hold_300 -- <existing session-host.exe>
//! Only the fixture is built. A single unmodified host launches this headless test peer.
use protocol::{Connection, Credential, Input, Request, Target, Update, pipe, receive, send};
use russh::{
    Channel, ChannelId, Pty,
    keys::{Algorithm, HashAlg, PrivateKey},
    server::{self, Session},
};
use std::{
    env, fs,
    path::PathBuf,
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, windows::named_pipe::NamedPipeClient},
    process::Command,
    time::{sleep, timeout},
};

const N: u64 = 300;
const HOLD: u64 = 65;

struct Echo {
    id: u64,
    secret: String,
    shell: Option<ChannelId>,
}

impl server::Handler for Echo {
    type Error = russh::Error;
    async fn auth_password(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<server::Auth, Self::Error> {
        Ok(
            if user == format!("fixture-{}", self.id) && password == self.secret {
                server::Auth::Accept
            } else {
                server::Auth::reject()
            },
        )
    }
    async fn channel_open_session(
        &mut self,
        _: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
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
        self.shell = Some(id);
        s.channel_success(id)
    }
    async fn data(
        &mut self,
        id: ChannelId,
        bytes: &[u8],
        s: &mut Session,
    ) -> Result<(), Self::Error> {
        assert_eq!(Some(id), self.shell);
        // Echo only: never interpret terminal input as a command.
        s.data(
            id,
            format!(
                "\x1b[H\x1b[2K{}:{}",
                self.id,
                String::from_utf8_lossy(bytes)
            )
            .into_bytes(),
        )
    }
}

async fn next(pipe: &mut NamedPipeClient) -> Update {
    loop {
        match timeout(Duration::from_secs(15), receive(pipe))
            .await
            .expect("timeout waiting for host")
            .unwrap()
        {
            Update::Frame(..) | Update::Transfers(..) | Update::Tunnels(..) => continue,
            Update::Disconnected(id) => panic!("session {id} disconnected"),
            u => return u,
        }
    }
}

async fn sweep(pipe: &mut NamedPipeClient, round: u64) {
    let mut latency = Vec::new();
    for id in 1..=N {
        let at = Instant::now();
        send(pipe, &Request::Select(id)).await.unwrap();
        assert!(
            matches!(next(pipe).await, Update::Layout(tabs, Some(active))
            if active==id && tabs.len()==N as usize && tabs.iter().all(|t|t.online))
        );
        let text = format!("round-{round}-{id}");
        let expected = format!("{id}:{text}");
        send(pipe, &Request::Key(id, Input::Text(text)))
            .await
            .unwrap();
        timeout(Duration::from_secs(5), async {
            loop {
                match receive(pipe).await.unwrap() {
                    Update::Frame(active, f) if active == id && f.lines[0] == expected => break,
                    Update::Disconnected(d) => panic!("lost session {d}"),
                    _ => {}
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("missing echo: round={round} session={id}"));
        latency.push(at.elapsed().as_micros());
    }
    latency.sort_unstable();
    println!(
        "round={round} echo={N}/{N} median_us={} p95_us={} max_us={}",
        latency[149], latency[284], latency[299]
    );
}

async fn peer(pid: u32) {
    let mut client = pipe::connect(pid).unwrap();
    assert!(matches!(next(&mut client).await, Update::Form(None)));
    let start = Instant::now();
    for id in 1..=N {
        if id > 1 {
            send(&mut client, &Request::New).await.unwrap();
            assert!(matches!(next(&mut client).await, Update::Layout(_, None)));
            assert!(matches!(next(&mut client).await, Update::Form(None)));
        }
        let target = Target {
            host: "127.0.0.1".into(),
            port: env::var("EC_TEST_PORT").unwrap().parse().unwrap(),
            user: format!("fixture-{id}"),
            pin: env::var("EC_TEST_PIN").unwrap(),
        };
        send(
            &mut client,
            &Request::Connect(Connection {
                target,
                identity: None,
                profile: None,
                jump: None,
            }),
        )
        .await
        .unwrap();
        assert!(matches!(next(&mut client).await, Update::Password));
        send(
            &mut client,
            &Request::Authenticate(Credential::Password(env::var("EC_TEST_AUTH").unwrap())),
        )
        .await
        .unwrap();
        assert!(
            matches!(next(&mut client).await,Update::Layout(tabs,Some(active))
            if active==id && tabs.len()==id as usize && tabs.iter().all(|t|t.online)),
            "connection {id} failed"
        );
        if id % 50 == 0 {
            println!("online={id} elapsed_ms={}", start.elapsed().as_millis());
        }
    }
    let full = Instant::now();
    sweep(&mut client, 1).await;
    println!("idle_start seconds={HOLD}");
    sleep(Duration::from_secs(HOLD)).await;
    sweep(&mut client, 2).await;
    println!("full_online_ms={}", full.elapsed().as_millis());
    fs::write("verified", b"ok").unwrap();
    send(&mut client, &Request::End).await.unwrap();
    while receive::<Update>(&mut client).await.is_ok() {}
}

async fn run(bin: PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let host = dir.join("session-host.exe");
    fs::copy(bin, &host).unwrap();
    fs::copy(env::current_exe().unwrap(), dir.join("desktop.exe")).unwrap();
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let pin = key.public_key().fingerprint(HashAlg::Sha256).to_string();
    let mut config = server::Config::default();
    config.keys.push(key);
    let config = Arc::new(config);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let secret = format!("{:032x}", rand::random::<u128>());
    let mut child = Command::new(host)
        .arg("--console")
        .current_dir(dir)
        .env("APPDATA", dir)
        .env("LOCALAPPDATA", dir)
        .env("EC_TEST_PIN", pin)
        .env("EC_TEST_PORT", port.to_string())
        .env("EC_TEST_AUTH", &secret)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    println!("host_pid={} port={port}", child.id().unwrap());
    let mut connections = Vec::new();
    for id in 1..=N {
        let (socket, _) = tokio::select! {
            result=listener.accept()=>result.unwrap(),
            status=child.wait()=>panic!("session-host exited before connection {id}: {status:?}"),
        };
        let stream = server::run_stream(
            config.clone(),
            socket,
            Echo {
                id,
                secret: secret.clone(),
                shell: None,
            },
        )
        .await
        .unwrap();
        connections.push(tokio::spawn(stream));
    }
    // No reconnection possible after this point.
    drop(listener);
    let status = child.wait().await.unwrap();
    assert!(
        status.success() && dir.join("verified").is_file(),
        "SSH peer did not verify all sessions"
    );
    for stream in connections {
        let _ = timeout(Duration::from_secs(5), stream)
            .await
            .expect("transport not released")
            .unwrap();
    }
    println!("PASS connections={N} echoes={} closed={N}", 2 * N);
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let arg = env::args()
        .nth(1)
        .expect("supply the existing session-host.exe path");
    if let Ok(pid) = arg.parse::<u32>() {
        peer(pid).await;
    } else {
        timeout(Duration::from_secs(240), run(arg.into()))
            .await
            .expect("fixture timed out");
    }
}
