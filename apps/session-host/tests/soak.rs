//! Twenty isolated loopback SSH sessions with concurrent SFTP transfers and reattach soak.
#[path = "loopback/sftp.rs"]
mod sftp;

use protocol::{
    Connection, Credential, Input, Request, Target, Update,
    files::{Plan, Side, State, Transfer},
    pipe, receive, send,
};
use russh::{
    Channel, ChannelId, Pty,
    keys::{Algorithm, HashAlg, PrivateKey},
    server::{self, Session},
};
use std::{
    collections::HashMap,
    env, fs,
    io::Write,
    net::Ipv4Addr,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, windows::named_pipe::NamedPipeClient},
    process::Command,
    time::{sleep, timeout},
};
use windows_sys::Win32::System::{
    ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX},
    Threading::{GetProcessHandleCount, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
};

const COUNT: u64 = 20;
const FILE_SIZE: usize = 256 * 1024;

struct Echo {
    id: u64,
    secret: String,
    received: Arc<Mutex<Vec<String>>>,
    root: PathBuf,
    shell: Option<ChannelId>,
    channels: HashMap<ChannelId, Channel<server::Msg>>,
}

impl server::Handler for Echo {
    type Error = russh::Error;

    async fn auth_password(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<server::Auth, Self::Error> {
        Ok(
            if user == format!("soak-{:02}", self.id) && password == self.secret {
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
                cut: None,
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
            let mut timer = tokio::time::interval(Duration::from_millis(100));
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            for seq in 0u64.. {
                timer.tick().await;
                let text = format!(
                    "\x1b[2;1H{}",
                    format!("soak-{source:02}:{seq:010} {}\r\n", ".".repeat(40)).repeat(4)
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
        s.data(id, format!("\x1b[H\x1b[2K{marker}").into_bytes())
    }
}

#[derive(Clone, Copy, Default)]
struct MemSample {
    ws_bytes: usize,
    peak_ws_bytes: usize,
    private_bytes: usize,
    handles: u32,
}

fn sample_process(pid: u32) -> Option<MemSample> {
    // SAFETY: OpenProcess handle is wrapped in OwnedHandle; struct sizes are exact.
    unsafe {
        let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if raw.is_null() {
            return None;
        }
        let handle = OwnedHandle::from_raw_handle(raw);
        let mut mem: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        mem.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        if K32GetProcessMemoryInfo(
            handle.as_raw_handle(),
            (&mut mem as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            mem.cb,
        ) == 0
        {
            return None;
        }
        let mut handles = 0u32;
        let _ = GetProcessHandleCount(handle.as_raw_handle(), &mut handles);
        Some(MemSample {
            ws_bytes: mem.WorkingSetSize,
            peak_ws_bytes: mem.PeakWorkingSetSize,
            private_bytes: mem.PrivateUsage,
            handles,
        })
    }
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
}

fn pattern_bytes(session: u64, cycle: u64) -> Vec<u8> {
    let seed = ((session * 31 + cycle * 17) & 0xff) as u8;
    (0..FILE_SIZE)
        .map(|i| seed.wrapping_add((i % 251) as u8))
        .collect()
}

fn log_line(log_path: Option<&Path>, line: &str) {
    println!("{line}");
    if let Some(p) = log_path
        && let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(p)
    {
        let _ = writeln!(f, "{line}");
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let arg = env::args().nth(1).unwrap_or_default();
    if let Ok(pid) = arg.parse::<u32>() {
        return peer(pid).await;
    }
    let mut soak_secs: u64 = 2;
    let mut host_bin = PathBuf::from(env!("CARGO_BIN_EXE_session-host"));
    let mut log_path: Option<PathBuf> = None;

    let mut args = env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--soak-secs" => {
                soak_secs = args.next().expect("missing --soak-secs").parse().unwrap();
            }
            "--host" => {
                host_bin = PathBuf::from(args.next().expect("missing --host"));
            }
            "--log" => {
                log_path = Some(PathBuf::from(args.next().expect("missing --log")));
            }
            _ => {}
        }
    }

    let wall_limit = Duration::from_secs(soak_secs + 600);
    timeout(wall_limit, run(soak_secs, host_bin, log_path))
        .await
        .expect("soak harness exceeded hard wall limit");
}

async fn run(soak_secs: u64, host_bin: PathBuf, log_path: Option<PathBuf>) {
    let me = env::current_exe().unwrap();
    let tmp = tempfile::tempdir_in(me.parent().unwrap()).unwrap();
    let dir = tmp.path().to_path_buf();
    let host = dir.join("session-host.exe");
    let ui = dir.join("desktop.exe");
    fs::copy(&host_bin, &host).unwrap();
    fs::copy(&me, &ui).unwrap();
    let local_dir = dir.join("local");
    fs::create_dir(&local_dir).unwrap();

    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let pin = key.public_key().fingerprint(HashAlg::Sha256).to_string();
    let mut config = server::Config::default();
    config.keys.push(key);
    let config = Arc::new(config);
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let secret = format!("{:032x}", rand::random::<u128>());

    let start_ms = now_ms();
    let deadline_ms = start_ms + (soak_secs as u128) * 1000;
    let long_mode = soak_secs >= 60;
    let reattach_every: u64 = if long_mode { 360 } else { 1 };
    let pace_ms: u64 = if long_mode { 4000 } else { 0 };

    log_line(
        log_path.as_deref(),
        &format!(
            "[soak] starting sessions={COUNT} duration_secs={soak_secs} host={}",
            host_bin.file_name().unwrap().to_string_lossy()
        ),
    );

    let spawn_at = Instant::now();
    let mut child = Command::new(&host)
        .arg("--console")
        .current_dir(&dir)
        .env("APPDATA", &dir)
        .env("LOCALAPPDATA", &dir)
        .env("EC_PIN", &pin)
        .env("EC_PORT", listener.local_addr().unwrap().port().to_string())
        .env("EC_FIXTURE", &secret)
        .env("EC_SOAK_START_MS", start_ms.to_string())
        .env("EC_SOAK_DEADLINE_MS", deadline_ms.to_string())
        .env("EC_SOAK_REATTACH_EVERY", reattach_every.to_string())
        .env("EC_SOAK_PACE_MS", pace_ms.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let host_pid = child.id().unwrap();
    let mut console = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let mut servers = Vec::with_capacity(COUNT as usize);
    for id in 1..=COUNT {
        let (socket, _) = tokio::select! {
            res = listener.accept() => res.unwrap(),
            _ = child.wait() => panic!("session-host exited before all 20 sessions connected"),
        };
        let received = Arc::new(Mutex::new(Vec::new()));
        let root = dir.join(format!("remote-{id:02}"));
        let slow = root.join("slow");
        fs::create_dir_all(&slow).unwrap();
        fs::write(slow.join(format!("down-{id:02}.bin")), pattern_bytes(id, 0)).unwrap();
        let echo = Echo {
            id,
            secret: secret.clone(),
            received: received.clone(),
            root,
            shell: None,
            channels: HashMap::new(),
        };
        let stream = server::run_stream(config.clone(), socket, echo)
            .await
            .unwrap();
        servers.push((id, received, tokio::spawn(stream)));
    }
    drop(listener);
    let connect_20_ms = spawn_at.elapsed().as_millis();
    log_line(
        log_path.as_deref(),
        &format!("[soak] 20 SSH sessions connected in {connect_20_ms} ms; host_pid={host_pid}"),
    );

    // Background sampler + progress monitor while host/peer run through reattaches.
    let sampler_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sampler_flag = sampler_stop.clone();
    let sampler_dir = dir.clone();
    let sampler_log = log_path.clone();
    let sample_stats = Arc::new(Mutex::new((0usize, 0usize, 0u32, 0usize, 0usize, 0u32)));
    let stats_ref = sample_stats.clone();
    let sampler = tokio::spawn(async move {
        let interval = Duration::from_secs(if long_mode { 30 } else { 1 });
        let report_every = Duration::from_secs(if long_mode { 300 } else { 5 });
        let mut tick = tokio::time::interval(interval);
        let mut last_report = Instant::now();
        let start = Instant::now();
        while !sampler_flag.load(std::sync::atomic::Ordering::Relaxed) {
            tick.tick().await;
            if let Some(s) = sample_process(host_pid) {
                let mut g = stats_ref.lock().unwrap();
                g.0 = g.0.max(s.ws_bytes.max(s.peak_ws_bytes));
                g.1 = g.1.max(s.private_bytes);
                g.2 = g.2.max(s.handles);
                g.3 = s.ws_bytes;
                g.4 = s.private_bytes;
                g.5 = s.handles;
                drop(g);
                if last_report.elapsed() >= report_every {
                    last_report = Instant::now();
                    let progress = fs::read_to_string(sampler_dir.join("progress.txt"))
                        .unwrap_or_else(|_| "initializing".into());
                    log_line(
                        sampler_log.as_deref(),
                        &format!(
                            "[soak] elapsed={}s/{soak_secs}s ws={:.2}MiB private={:.2}MiB handles={} {}",
                            start.elapsed().as_secs(),
                            s.ws_bytes as f64 / (1024.0 * 1024.0),
                            s.private_bytes as f64 / (1024.0 * 1024.0),
                            s.handles,
                            progress.trim()
                        ),
                    );
                }
            }
        }
    });

    // Supervisor loop: whenever peer detaches, host prints console prompt '>' -> send '\n' to reattach.
    let mut buf = Vec::new();
    let mut reattaches = 0u64;
    loop {
        buf.clear();
        let n = stdout.read_until(b'>', &mut buf).await.unwrap();
        if n == 0 {
            break;
        }
        if dir.join("soak-finished").exists() {
            break;
        }
        reattaches += 1;
        sleep(Duration::from_millis(300)).await;
        console.write_all(b"\n").await.unwrap();
        console.flush().await.unwrap();
    }
    drop(console);
    drop(stdout);
    let end_start = Instant::now();
    let status = timeout(Duration::from_secs(15), child.wait())
        .await
        .expect("session-host did not exit cleanly after End")
        .unwrap();
    let exit_ms = end_start.elapsed().as_millis();
    drop(child);
    assert!(status.success(), "session-host exit failed: {status}");
    sampler_stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = sampler.await;

    // Verify all 20 SSH transports closed cleanly and check exact per-session byte sequences.
    let expected_raw = fs::read_to_string(dir.join("expected-markers.txt")).unwrap();
    let mut expected_by_session: HashMap<u64, Vec<String>> = HashMap::new();
    for line in expected_raw.lines() {
        if let Some((sid, marker)) = line.split_once(':') {
            expected_by_session
                .entry(sid.parse().unwrap())
                .or_default()
                .push(marker.to_owned());
        }
    }
    for (id, received, server) in servers {
        let _ = timeout(Duration::from_secs(10), server)
            .await
            .expect("SSH server transport not released on host exit")
            .unwrap();
        let got = received.lock().unwrap();
        let exp = expected_by_session.remove(&id).unwrap_or_default();
        assert_eq!(
            *got, exp,
            "session {id} marker mismatch (cross-session bleed or lost/replayed input)"
        );
        let slow = dir.join(format!("remote-{id:02}")).join("slow");
        for entry in fs::read_dir(&slow).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            assert!(
                !name.ends_with(".part"),
                "leftover temp file in remote-{id:02}: {name}"
            );
        }
    }
    assert!(
        pipe::connect(host_pid).is_err(),
        "session-host named pipe still open after exit"
    );
    fs::remove_file(&host).expect("session-host binary still locked after exit");

    let (peak_ws, peak_priv, peak_handles, final_ws, final_priv, final_handles) =
        *sample_stats.lock().unwrap();
    let summary = fs::read_to_string(dir.join("summary.txt")).unwrap();
    let elapsed_s = (now_ms().saturating_sub(start_ms)) / 1000;
    log_line(
        log_path.as_deref(),
        &format!(
            "PASS: 20 SSH sessions + concurrent SFTP soak completed; elapsed={elapsed_s}s connect_20_ms={connect_20_ms} reattaches={reattaches} host_exit_ms={exit_ms} peak_ws={:.2}MiB peak_private={:.2}MiB peak_handles={peak_handles} final_ws={:.2}MiB final_private={:.2}MiB final_handles={final_handles} {}",
            peak_ws as f64 / (1024.0 * 1024.0),
            peak_priv as f64 / (1024.0 * 1024.0),
            final_ws as f64 / (1024.0 * 1024.0),
            final_priv as f64 / (1024.0 * 1024.0),
            summary.trim()
        ),
    );
}

struct Peer {
    pipe: NamedPipeClient,
    jobs: Vec<Transfer>,
}

impl Peer {
    async fn next_non_frame(&mut self) -> Update {
        loop {
            let u = receive(&mut self.pipe).await.unwrap();
            match u {
                Update::Frame(..) => continue,
                Update::Transfers(j) => {
                    self.jobs = j;
                    continue;
                }
                Update::FileError(e) => panic!("unexpected file error during soak: {e:?}"),
                Update::Disconnected(id) => panic!("unexpected disconnect on session {id}"),
                other => return other,
            }
        }
    }

    async fn select(&mut self, id: u64) {
        send(&mut self.pipe, &Request::Select(id)).await.unwrap();
        loop {
            let u = self.next_non_frame().await;
            if matches!(u, Update::Layout(_, Some(active)) if active == id) {
                return;
            }
        }
    }

    async fn mark(&mut self, id: u64, marker: String) -> u128 {
        let start = Instant::now();
        send(&mut self.pipe, &Request::Select(id)).await.unwrap();
        // Inject stale sibling input in same burst to verify strict per-session routing.
        send(
            &mut self.pipe,
            &Request::Key(id % COUNT + 1, Input::Text("stale".into())),
        )
        .await
        .unwrap();
        send(
            &mut self.pipe,
            &Request::Key(id, Input::Text(marker.clone())),
        )
        .await
        .unwrap();
        let mut selected = false;
        loop {
            match receive(&mut self.pipe).await.unwrap() {
                Update::Layout(_, Some(active)) if active == id => {
                    selected = true;
                }
                Update::Layout(..) => {}
                Update::Transfers(j) => {
                    self.jobs = j;
                }
                Update::FileError(e) => panic!("unexpected file error: {e:?}"),
                Update::Disconnected(d) => panic!("unexpected disconnect: {d}"),
                Update::Frame(active, f) if selected && active == id => {
                    if !f.lines[1].is_empty() {
                        assert!(
                            f.lines[1].starts_with(&format!("soak-{id:02}:")),
                            "wrong stream on tab {id}: {}",
                            f.lines[1]
                        );
                    }
                    if f.lines[0] == marker && !f.lines[1].is_empty() {
                        return start.elapsed().as_micros();
                    }
                }
                Update::Frame(..) => {}
                other => panic!(
                    "unexpected update during mark: {:?}",
                    std::mem::discriminant(&other)
                ),
            }
        }
    }

    async fn wait_jobs(&mut self, ids: &[u64]) {
        loop {
            let done = ids.iter().all(|id| {
                self.jobs.iter().any(|t| {
                    if t.id != *id {
                        return false;
                    }
                    if let State::Failed(p) = t.state {
                        panic!("transfer {id} failed during soak: {p:?}");
                    }
                    t.state == State::Done
                })
            });
            if done {
                return;
            }
            match receive(&mut self.pipe).await.unwrap() {
                Update::Transfers(j) => self.jobs = j,
                Update::FileError(e) => panic!("file error while waiting jobs: {e:?}"),
                Update::Disconnected(id) => panic!("session {id} disconnected while transferring"),
                _ => {}
            }
        }
    }
}

struct StateData {
    cycle: u64,
    next_job_id: u64,
    transfers: u64,
    reattaches: u64,
    startup_ms: u128,
    latencies: Vec<u128>,
}

fn load_state(dir: &Path) -> StateData {
    let p = dir.join("state.txt");
    let Ok(raw) = fs::read_to_string(p) else {
        return StateData {
            cycle: 0,
            next_job_id: 0,
            transfers: 0,
            reattaches: 0,
            startup_ms: 0,
            latencies: Vec::new(),
        };
    };
    let mut lines = raw.lines();
    let header: Vec<u128> = lines
        .next()
        .unwrap()
        .split(',')
        .map(|s| s.parse().unwrap())
        .collect();
    let latencies = lines
        .next()
        .unwrap_or("")
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().unwrap())
        .collect();
    StateData {
        cycle: header[0] as u64,
        next_job_id: header[1] as u64,
        transfers: header[2] as u64,
        reattaches: header[3] as u64,
        startup_ms: header[4],
        latencies,
    }
}

fn save_state(dir: &Path, st: &StateData) {
    let lat: String = st
        .latencies
        .iter()
        .map(u128::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let body = format!(
        "{},{},{},{},{}\n{lat}\n",
        st.cycle, st.next_job_id, st.transfers, st.reattaches, st.startup_ms
    );
    fs::write(dir.join("state.txt"), body).unwrap();
}

async fn peer(pid: u32) {
    pipe::verify_host_image(pid).unwrap();
    let dir = env::current_dir().unwrap();
    let start_ms: u128 = env::var("EC_SOAK_START_MS").unwrap().parse().unwrap();
    let deadline_ms: u128 = env::var("EC_SOAK_DEADLINE_MS").unwrap().parse().unwrap();
    let reattach_every: u64 = env::var("EC_SOAK_REATTACH_EVERY").unwrap().parse().unwrap();
    let pace_ms: u64 = env::var("EC_SOAK_PACE_MS").unwrap().parse().unwrap();

    let mut client = Peer {
        pipe: pipe::connect(pid).unwrap(),
        jobs: Vec::new(),
    };
    let mut st = load_state(&dir);

    let first = client.next_non_frame().await;
    if matches!(first, Update::Form(None)) {
        st.startup_ms = now_ms().saturating_sub(start_ms);
        let port: u16 = env::var("EC_PORT").unwrap().parse().unwrap();
        let pin = env::var("EC_PIN").unwrap();
        let secret = env::var("EC_FIXTURE").unwrap();
        for id in 1..=COUNT {
            if id > 1 {
                send(&mut client.pipe, &Request::New).await.unwrap();
                assert!(matches!(
                    client.next_non_frame().await,
                    Update::Layout(_, None)
                ));
                assert!(matches!(client.next_non_frame().await, Update::Form(None)));
            }
            let target = Target {
                host: Ipv4Addr::LOCALHOST.to_string(),
                port,
                user: format!("soak-{id:02}"),
                pin: pin.clone(),
            };
            send(
                &mut client.pipe,
                &Request::Connect(Connection {
                    target,
                    identity: Some(id as i64),
                    profile: None,
                    jump: None,
                }),
            )
            .await
            .unwrap();
            assert!(matches!(client.next_non_frame().await, Update::Password));
            send(
                &mut client.pipe,
                &Request::Authenticate(Credential::Password(secret.clone())),
            )
            .await
            .unwrap();
            assert!(matches!(
                client.next_non_frame().await,
                Update::Layout(tabs, Some(active)) if active == id && tabs.len() == id as usize
            ));
        }
    } else if let Update::Layout(tabs, active) = first {
        assert_eq!(tabs.len(), COUNT as usize);
        assert!(active.is_some());
        assert!(tabs.iter().all(|t| t.online));
        st.reattaches += 1;
    } else {
        panic!("unexpected initial update");
    }

    let local_dir = dir.join("local");
    let mut expected_file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("expected-markers.txt"))
        .unwrap();

    let mut cycles_this_attach = 0u64;
    loop {
        let cycle = st.cycle;
        // 1. Submit 4 concurrent SFTP transfers across 4 different sessions (2 up, 2 down).
        let base_s = (cycle * 4) % COUNT;
        let s_up1 = (base_s % COUNT) + 1;
        let s_up2 = ((base_s + 1) % COUNT) + 1;
        let s_dn1 = ((base_s + 2) % COUNT) + 1;
        let s_dn2 = ((base_s + 3) % COUNT) + 1;

        let up1_bytes = pattern_bytes(s_up1, cycle + 1);
        let up2_bytes = pattern_bytes(s_up2, cycle + 1);
        let up1_name = format!("up-{s_up1:02}.bin");
        let up2_name = format!("up-{s_up2:02}.bin");
        let dn1_name = format!("down-{s_dn1:02}.bin");
        let dn2_name = format!("down-{s_dn2:02}.bin");
        fs::write(local_dir.join(&up1_name), &up1_bytes).unwrap();
        fs::write(local_dir.join(&up2_name), &up2_bytes).unwrap();

        let mut job_ids = Vec::with_capacity(4);
        for (sid, from, name) in [
            (s_up1, Side::Local, up1_name.clone()),
            (s_up2, Side::Local, up2_name.clone()),
            (s_dn1, Side::Remote, dn1_name.clone()),
            (s_dn2, Side::Remote, dn2_name.clone()),
        ] {
            client.select(sid).await;
            let overwrite = if from == Side::Local {
                dir.join(format!("remote-{sid:02}/slow"))
                    .join(&name)
                    .exists()
            } else {
                local_dir.join(&name).exists()
            };
            let plan = Plan {
                options: Default::default(),
                dir: false,
                from,
                local: local_dir.to_str().unwrap().into(),
                remote: "/slow".into(),
                name,
            };
            st.next_job_id += 1;
            job_ids.push(st.next_job_id);
            send(&mut client.pipe, &Request::Transfer(sid, plan, overwrite))
                .await
                .unwrap();
        }

        // 2. While transfers are in flight, sweep interactive SSH sessions and measure latency.
        let sweep_sessions: Vec<u64> = if cycle == 0 {
            (1..=COUNT).collect()
        } else {
            (0..4).map(|k| ((cycle * 4 + k) % COUNT) + 1).collect()
        };
        for sid in sweep_sessions {
            let marker = format!("s{sid:02}-c{cycle:06}");
            let us = client.mark(sid, marker.clone()).await;
            st.latencies.push(us);
            writeln!(expected_file, "{sid}:{marker}").unwrap();
        }
        expected_file.flush().unwrap();

        // 3. Wait for all 4 concurrent transfers to finish and verify exact byte equality.
        client.wait_jobs(&job_ids).await;
        assert_eq!(
            fs::read(dir.join(format!("remote-{s_up1:02}/slow")).join(&up1_name)).unwrap(),
            up1_bytes
        );
        assert_eq!(
            fs::read(dir.join(format!("remote-{s_up2:02}/slow")).join(&up2_name)).unwrap(),
            up2_bytes
        );
        assert_eq!(
            fs::read(local_dir.join(&dn1_name)).unwrap(),
            pattern_bytes(s_dn1, 0)
        );
        assert_eq!(
            fs::read(local_dir.join(&dn2_name)).unwrap(),
            pattern_bytes(s_dn2, 0)
        );

        st.cycle += 1;
        st.transfers += 4;
        cycles_this_attach += 1;

        let last_lat = *st.latencies.last().unwrap_or(&0);
        fs::write(
            dir.join("progress.txt"),
            format!(
                "cycles={} transfers={} reattaches={} samples={} last_lat_us={last_lat}",
                st.cycle,
                st.transfers,
                st.reattaches,
                st.latencies.len()
            ),
        )
        .unwrap();

        if now_ms() >= deadline_ms && st.reattaches >= 1 {
            break;
        }
        if cycles_this_attach >= reattach_every {
            save_state(&dir, &st);
            return; // Detach; supervisor will reattach a fresh peer process.
        }
        if pace_ms > 0 {
            sleep(Duration::from_millis(pace_ms)).await;
        }
    }

    let mut sorted = st.latencies.clone();
    sorted.sort_unstable();
    let n = sorted.len().max(1);
    let med = sorted[n / 2];
    let p95 = sorted[(n * 95 / 100).min(n - 1)];
    let max = *sorted.last().unwrap_or(&0);
    fs::write(
        dir.join("summary.txt"),
        format!(
            "startup_ms={} cycles={} transfers={} samples={} median_us={med} p95_us={p95} max_us={max}",
            st.startup_ms, st.cycle, st.transfers, st.latencies.len()
        ),
    )
    .unwrap();
    fs::write(dir.join("soak-finished"), b"ok").unwrap();
    send(&mut client.pipe, &Request::End).await.unwrap();
    while let Ok(Update::Frame(..) | Update::Transfers(..)) = receive(&mut client.pipe).await {}
}
