use crate::{SharedTerminal, Terminal, demo_loop, ssh};
use protocol::{Connection, Input, Request, SessionId, Tab, Update};
use std::{io, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{Mutex, mpsc},
    task::JoinHandle,
    time,
};

struct Pending {
    connection: Connection,
    handshake: ssh::Handshake,
    jump: bool,
    jump_handle: Option<Arc<russh::client::Handle<ssh::ServerPin>>>,
}

impl Pending {
    fn target(&mut self) -> &mut protocol::Target {
        if self.jump {
            self.connection.jump.as_mut().expect("pending jump")
        } else {
            &mut self.connection.target
        }
    }

    fn prompt(&mut self) -> Update {
        let mut target = self.target().clone();
        if let Some(key) = self.handshake.unconfirmed() {
            target.pin = key.to_owned();
            Update::HostKey {
                target,
                jump: self.jump,
            }
        } else if self.jump {
            Update::JumpPassword(target)
        } else {
            Update::Password
        }
    }

    fn confirm(&mut self, target: protocol::Target, jump: bool) -> bool {
        let Update::HostKey {
            target: expected,
            jump: stage,
        } = self.prompt()
        else {
            return false;
        };
        if stage != jump || target != expected || !self.handshake.confirm(&target.pin) {
            return false;
        }
        *self.target() = target;
        true
    }
}

struct Session {
    tab: Tab,
    screen: SharedTerminal,
    transport: Option<ssh::Transport>,
    input: mpsc::Sender<Input>,
    worker: JoinHandle<()>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

#[derive(Default)]
pub struct Workspace {
    sessions: Vec<Session>,
    active: Option<SessionId>,
    last_active: Option<SessionId>,
    split: Option<protocol::Split>,
    next: SessionId,
    transfers: crate::transfer::Queue,
    tunnels: crate::tunnels::Manager,
    metrics: Arc<std::sync::Mutex<crate::metrics::State>>,
}

impl Workspace {
    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    #[cfg(windows)]
    pub fn tray_items(&self) -> Vec<crate::tray::Item> {
        self.sessions
            .iter()
            .map(|s| crate::tray::Item {
                id: s.tab.id,
                label: s.tab.label().to_owned(),
                task: s.worker.abort_handle(),
            })
            .collect()
    }

    pub fn select(&mut self, id: SessionId) -> bool {
        let present = self.sessions.iter().any(|s| s.tab.id == id);
        if present {
            self.active = Some(id)
        }
        present
    }

    pub fn resume(&mut self) {
        if self.active.is_none() {
            let candidate = self
                .last_active
                .filter(|id| self.sessions.iter().any(|s| s.tab.id == *id))
                .or_else(|| self.sessions.last().map(|s| s.tab.id));
            self.active = candidate;
        }
    }

    fn set_split(&mut self, split: Option<protocol::Split>) {
        self.split = split.filter(|pair| {
            self.active.and_then(|id| pair.other(id)).is_some()
                && [pair.first, pair.second]
                    .iter()
                    .all(|id| self.sessions.iter().any(|s| s.tab.id == *id))
        });
    }

    fn current(&self) -> Option<&Session> {
        self.sessions.iter().find(|s| Some(s.tab.id) == self.active)
    }

    fn watched_session(&self) -> Option<&Session> {
        let id = self.split?.other(self.active?)?;
        self.sessions.iter().find(|s| s.tab.id == id)
    }

    fn open(&mut self, connected: Option<(Connection, ssh::Session)>) {
        self.next += 1;
        let id = self.next;
        let (tx, rx) = mpsc::channel(128);
        let screen = Arc::new(Mutex::new(Terminal::new(connected.is_none(), tx.clone())));
        let backend = screen.clone();
        let transport = connected.as_ref().map(|(_, ssh)| ssh.transport());
        let (connection, worker) = match connected {
            Some((connection, ssh)) => (
                Some(connection),
                tokio::spawn(async move {
                    let _ = ssh.run(backend, rx).await;
                }),
            ),
            None => (None, tokio::spawn(demo_loop(backend, rx))),
        };
        self.sessions.push(Session {
            tab: Tab {
                id,
                connection,
                online: true,
                local: false,
                log_file: None,
            },
            screen,
            transport,
            input: tx,
            worker,
        });
        self.active = Some(id);
    }

    fn open_local(&mut self) {
        self.next += 1;
        let id = self.next;
        let (tx, rx) = mpsc::channel(128);
        let screen = Arc::new(Mutex::new(Terminal::new(false, tx.clone())));
        let backend = screen.clone();
        let worker = tokio::spawn(crate::local::run(backend, rx));
        self.sessions.push(Session {
            tab: Tab {
                id,
                connection: None,
                online: true,
                local: true,
                log_file: None,
            },
            screen,
            transport: None,
            input: tx,
            worker,
        });
        self.active = Some(id);
    }

    fn close(&mut self, id: SessionId) {
        self.tunnels.stop_for_session(id);
        self.metrics.lock().unwrap().remove(id);
        let sibling = self.split.and_then(|pair| pair.other(id));
        if sibling.is_some() {
            self.split = None;
        }
        if let Some(i) = self.sessions.iter().position(|s| s.tab.id == id) {
            self.sessions.remove(i);
            if self.active == Some(id) {
                self.active = sibling.or_else(|| {
                    self.sessions
                        .get(i)
                        .or_else(|| self.sessions.last())
                        .map(|s| s.tab.id)
                });
            }
        }
    }

    async fn input(&self, id: SessionId, key: Input) -> io::Result<()> {
        if matches!(&key,Input::Text(s) if s.len()>16_384) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // Resize may target a visible split pane; keyboard input stays strictly on the active tab.
        if matches!(key, Input::Resize(_)) {
            if let Some(s) = self
                .sessions
                .iter()
                .find(|s| s.tab.id == id && s.tab.online)
            {
                let _ = s.input.send(key).await;
            }
            return Ok(());
        }
        // A late event after a close/switch must never fall through to a sibling.
        if let Some(s) = self.current().filter(|s| s.tab.id == id && s.tab.online) {
            s.screen.lock().await.follow();
            let _ = s.input.send(key).await;
        }
        Ok(())
    }

    pub async fn serve(&mut self, pipe: impl AsyncRead + AsyncWrite + Unpin) -> io::Result<()> {
        let (mut reader, mut writer) = tokio::io::split(pipe);
        let (tx, mut rx) = mpsc::channel(128);
        // Do not cancel a partially read message on a timer tick.
        let reading = async {
            loop {
                let request = protocol::receive(&mut reader).await?;
                tx.send(request)
                    .await
                    .map_err(|_| io::ErrorKind::BrokenPipe)?;
            }
        };
        let serving = async {
            let mut tick = time::interval(Duration::from_millis(16));
            tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
            // An unauthenticated connection belongs only to this UI attachment.
            let mut pending: Option<Pending> = None;
            let mut folders = tokio::task::JoinSet::<Update>::new();
            // A new UI receives the live pair before its first layout and frames.
            // No hostnames, credentials or process-local IDs are written to disk.
            if let Some(pair) = self.split {
                protocol::send(&mut writer, &Update::RestoreSplit(pair)).await?;
            }
            let mut layout = true;
            let mut progress = time::interval(Duration::from_millis(200));
            progress.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
            let mut previous = Vec::new();
            let mut previous_tunnels = Vec::new();
            loop {
                if layout {
                    layout = false;
                    if !self.sessions.is_empty() || self.next > 0 {
                        for session in &mut self.sessions {
                            session.tab.online &= !session.worker.is_finished();
                        }
                        let tabs = self.sessions.iter().map(|s| s.tab.clone()).collect();
                        protocol::send(&mut writer, &Update::Layout(tabs, self.active)).await?;
                    }
                    if let Some(s) = self.current() {
                        let frame = s.screen.lock().await.snapshot(true).unwrap();
                        protocol::send(&mut writer, &Update::Frame(s.tab.id, frame)).await?;
                    } else {
                        protocol::send(&mut writer, &Update::Form(None)).await?;
                    }
                    if let Some(s) = self.watched_session() {
                        let frame = s.screen.lock().await.snapshot(true).unwrap();
                        protocol::send(&mut writer, &Update::Frame(s.tab.id, frame)).await?;
                    }
                    let tunnels = self.tunnels.snapshot();
                    previous_tunnels = tunnels.clone();
                    protocol::send(&mut writer, &Update::Tunnels(tunnels)).await?;
                }
                let request = tokio::select! {
                    _=tick.tick()=>{
                        for s in &mut self.sessions {
                            if s.tab.online && s.worker.is_finished(){
                                s.tab.online=false;
                                self.tunnels.stop_for_session(s.tab.id);
                                protocol::send(&mut writer,&Update::Disconnected(s.tab.id)).await?;
                            }
                        }
                        if let Some(s)=self.current(){
                            let frame=s.screen.lock().await.snapshot(false);
                            if let Some(frame)=frame{
                                protocol::send(&mut writer,&Update::Frame(s.tab.id,frame)).await?;
                            }
                        }
                        if let Some(s)=self.watched_session(){
                            let frame=s.screen.lock().await.snapshot(false);
                            if let Some(frame)=frame{
                                protocol::send(&mut writer,&Update::Frame(s.tab.id,frame)).await?;
                            }
                        }
                        continue;
                    }
                    _=progress.tick()=>{
                        let jobs=self.transfers.snapshot();
                        if jobs!=previous {
                            previous=jobs.clone();
                            protocol::send(&mut writer,&Update::Transfers(jobs)).await?;
                        }
                        let tunnels=self.tunnels.snapshot();
                        if tunnels!=previous_tunnels {
                            previous_tunnels=tunnels.clone();
                            protocol::send(&mut writer,&Update::Tunnels(tunnels)).await?;
                        }
                        continue;
                    }
                    Some(result)=folders.join_next(),if !folders.is_empty()=>{
                        let update=result.map_err(io::Error::other)?;
                        protocol::send(&mut writer,&update).await?;
                        continue;
                    }
                    cmd=rx.recv()=>cmd.ok_or(io::ErrorKind::BrokenPipe)?,
                };
                match request {
                    Request::End => return Ok(()),
                    Request::Key(id, key) => self.input(id, key).await?,
                    Request::View(id, action) => {
                        if let Some(s) = self.current().filter(|s| s.tab.id == id) {
                            s.screen.lock().await.view(action);
                        }
                    }
                    Request::ToggleLog(id) => {
                        if let Some(s) = self
                            .sessions
                            .iter_mut()
                            .find(|s| s.tab.id == id && (s.tab.connection.is_some() || s.tab.local))
                        {
                            let label = s.tab.label().to_owned();
                            if let Ok(log_file) = s.screen.lock().await.toggle_log(id, &label) {
                                s.tab.log_file = log_file;
                                layout = true;
                            }
                        }
                    }
                    Request::Browse(id, req) => {
                        let ticket = req.ticket;
                        let side = req.side;
                        let link = self
                            .current()
                            .filter(|s| s.tab.id == id && s.tab.online)
                            .and_then(|s| s.transport.clone());
                        if let Some(link) = link
                            && folders.len() < 8
                        {
                            folders.spawn(async move {
                                Update::Folder(
                                    id,
                                    ticket,
                                    side,
                                    crate::files::browse(link, req).await,
                                )
                            });
                        } else {
                            let e = if folders.len() >= 8 {
                                protocol::files::Problem::Io
                            } else {
                                protocol::files::Problem::Disconnected
                            };
                            protocol::send(&mut writer, &Update::Folder(id, ticket, side, Err(e)))
                                .await?;
                        }
                    }
                    Request::ReadFile(id, ticket, path) => {
                        let link = self
                            .current()
                            .filter(|s| s.tab.id == id && s.tab.online)
                            .and_then(|s| s.transport.clone());
                        if let Some(link) = link
                            && folders.len() < 8
                        {
                            folders.spawn(async move {
                                Update::FileContent(
                                    id,
                                    ticket,
                                    crate::files::read_remote_text(link, path).await,
                                )
                            });
                        } else {
                            let e = if folders.len() >= 8 {
                                protocol::files::Problem::Busy
                            } else {
                                protocol::files::Problem::Disconnected
                            };
                            protocol::send(&mut writer, &Update::FileContent(id, ticket, Err(e)))
                                .await?;
                        }
                    }
                    Request::WriteFile(id, ticket, path, content, mtime) => {
                        let link = self
                            .current()
                            .filter(|s| s.tab.id == id && s.tab.online)
                            .and_then(|s| s.transport.clone());
                        if let Some(link) = link
                            && folders.len() < 8
                        {
                            folders.spawn(async move {
                                Update::FileSaved(
                                    id,
                                    ticket,
                                    crate::files::write_remote_text(link, path, content, mtime)
                                        .await,
                                )
                            });
                        } else {
                            let e = if folders.len() >= 8 {
                                protocol::files::Problem::Busy
                            } else {
                                protocol::files::Problem::Disconnected
                            };
                            protocol::send(&mut writer, &Update::FileSaved(id, ticket, Err(e)))
                                .await?;
                        }
                    }
                    Request::PollMetrics(id) => {
                        let target = self
                            .sessions
                            .iter()
                            .find(|s| s.tab.id == id && s.tab.online)
                            .map(|s| (s.tab.local, s.transport.clone()));
                        match target {
                            #[cfg(windows)]
                            Some((true, _)) if folders.len() < 8 => {
                                let state = self.metrics.clone();
                                folders.spawn(async move {
                                    let res = tokio::task::spawn_blocking(move || {
                                        crate::metrics::collect_local(id, state)
                                    })
                                    .await
                                    .unwrap_or_else(|_| Err("本机监控采集失败。".into()));
                                    Update::Metrics(id, res)
                                });
                            }
                            Some((false, Some(link))) if folders.len() < 8 => {
                                let state = self.metrics.clone();
                                folders.spawn(async move {
                                    Update::Metrics(
                                        id,
                                        crate::metrics::collect_ssh(id, link, state).await,
                                    )
                                });
                            }
                            _ => {
                                protocol::send(
                                    &mut writer,
                                    &Update::Metrics(
                                        id,
                                        Err("当前会话不支持主机监控或已离线。".into()),
                                    ),
                                )
                                .await?;
                            }
                        }
                    }
                    Request::ExecCommand(id, ticket, command) => {
                        let target = self
                            .sessions
                            .iter()
                            .find(|s| s.tab.id == id && s.tab.online)
                            .map(|s| (s.tab.local, s.transport.clone()));
                        match target {
                            #[cfg(windows)]
                            Some((true, _)) if folders.len() < 8 => {
                                folders.spawn(async move {
                                    let res = tokio::task::spawn_blocking(move || {
                                        exec_local_command(&command, 65_536)
                                    })
                                    .await
                                    .unwrap_or_else(|_| Err("本机命令执行失败。".into()));
                                    Update::CommandResult(id, ticket, res)
                                });
                            }
                            Some((false, Some(link))) if folders.len() < 8 => {
                                folders.spawn(async move {
                                    let res = link.exec_command(&command, 65_536, 20).await;
                                    Update::CommandResult(id, ticket, res)
                                });
                            }
                            _ => {
                                protocol::send(
                                    &mut writer,
                                    &Update::CommandResult(
                                        id,
                                        ticket,
                                        Err("当前会话已离线，无法执行命令。".into()),
                                    ),
                                )
                                .await?;
                            }
                        }
                    }
                    Request::Transfer(id, plan, overwrite) => {
                        let target = self
                            .current()
                            .filter(|s| s.tab.id == id && s.tab.online)
                            .and_then(|s| {
                                Some((
                                    s.tab.connection.as_ref()?.target.clone(),
                                    s.transport.clone()?,
                                ))
                            });
                        let result = match target {
                            Some((target, link)) => {
                                let peer = plan.options.peer.and_then(|other| {
                                    self.sessions
                                        .iter()
                                        .find(|s| s.tab.id == other && other != id && s.tab.online)
                                        .and_then(|s| {
                                            Some((
                                                s.tab.connection.as_ref()?.target.clone(),
                                                s.transport.clone()?,
                                            ))
                                        })
                                });
                                self.transfers
                                    .start(id, target, link, plan, overwrite, peer)
                            }
                            None => Err(protocol::files::Problem::Disconnected),
                        };
                        if let Err(error) = result {
                            protocol::send(&mut writer, &Update::FileError(error)).await?;
                        }
                        progress.reset_immediately();
                    }
                    Request::PauseTransfer(id, paused) => {
                        self.transfers.pause(id, paused);
                        progress.reset_immediately();
                    }
                    Request::CancelTransfer(id) => {
                        self.transfers.cancel(id);
                        progress.reset_immediately();
                    }
                    Request::StartTunnel(id, rule) => {
                        let info = self
                            .sessions
                            .iter()
                            .find(|s| s.tab.id == id && s.tab.online)
                            .and_then(|s| Some((s.tab.label().to_owned(), s.transport.clone()?)));
                        let res = match info {
                            Some((label, transport)) => {
                                self.tunnels.start(id, label, transport, rule).await
                            }
                            None => Err("所选 SSH 会话未在线或不支持端口转发。".into()),
                        };
                        if let Err(msg) = res {
                            protocol::send(&mut writer, &Update::TunnelError(msg)).await?;
                        }
                        progress.reset_immediately();
                    }
                    Request::StopTunnel(id) => {
                        self.tunnels.stop(id);
                        progress.reset_immediately();
                    }
                    Request::New => {
                        pending = None;
                        if self.active.is_some() {
                            self.last_active = self.active;
                        }
                        self.active = None;
                        layout = true;
                    }
                    Request::Select(id) => {
                        if self.select(id) {
                            pending = None;
                        }
                        layout = true;
                    }
                    Request::SetSplit(pair) => {
                        self.set_split(pair);
                        if let Some(s) = self.watched_session() {
                            let frame = s.screen.lock().await.snapshot(true).unwrap();
                            protocol::send(&mut writer, &Update::Frame(s.tab.id, frame)).await?;
                        }
                    }
                    Request::Close(id) => {
                        if self.transfers.busy(id) {
                            protocol::send(
                                &mut writer,
                                &Update::FileError(protocol::files::Problem::Busy),
                            )
                            .await?;
                        } else {
                            self.close(id);
                        }
                        layout = true;
                    }
                    Request::Demo if self.active.is_none() && pending.is_none() => {
                        self.open(None);
                        layout = true;
                    }
                    Request::Local if pending.is_none() => {
                        self.open_local();
                        layout = true;
                    }
                    Request::Connect(connection) if self.active.is_none() && pending.is_none() => {
                        let (result, jump) = if let Some(target) = connection.jump.clone() {
                            let reuse = self
                                .sessions
                                .iter()
                                .find(|s| {
                                    s.tab.online
                                        && s.tab
                                            .connection
                                            .as_ref()
                                            .is_some_and(|c| c.target == target)
                                })
                                .and_then(|s| s.transport.clone());
                            if let Some(transport) = reuse {
                                (
                                    ssh::Handshake::connect_via(
                                        &transport,
                                        connection.target.clone(),
                                    )
                                    .await,
                                    false,
                                )
                            } else {
                                (ssh::Handshake::connect(target).await, true)
                            }
                        } else {
                            (
                                ssh::Handshake::connect(connection.target.clone()).await,
                                false,
                            )
                        };
                        let prompt = match result {
                            Ok(handshake) => pending
                                .insert(Pending {
                                    connection,
                                    handshake,
                                    jump,
                                    jump_handle: None,
                                })
                                .prompt(),
                            Err(e) => Update::Form(Some(e)),
                        };
                        protocol::send(&mut writer, &prompt).await?;
                    }
                    Request::TrustHost { target, jump } => {
                        let p = pending.as_mut().ok_or(io::ErrorKind::InvalidData)?;
                        let prompt = if p.confirm(target, jump) {
                            p.prompt()
                        } else {
                            pending = None;
                            Update::Form(Some(protocol::Failure::Untrusted))
                        };
                        protocol::send(&mut writer, &prompt).await?;
                    }
                    Request::Authenticate(credential) => {
                        let Pending {
                            connection,
                            handshake,
                            jump,
                            jump_handle,
                        } = pending.take().ok_or(io::ErrorKind::InvalidData)?;
                        if jump {
                            let result = async {
                                let (handle, transport) =
                                    handshake.authenticate_jump(credential).await?;
                                let handshake = ssh::Handshake::connect_via(
                                    &transport,
                                    connection.target.clone(),
                                )
                                .await?;
                                Ok(Pending {
                                    connection,
                                    handshake,
                                    jump: false,
                                    jump_handle: Some(handle),
                                })
                            }
                            .await;
                            let prompt = match result {
                                Ok(next) => pending.insert(next).prompt(),
                                Err(e) => Update::Form(Some(e)),
                            };
                            protocol::send(&mut writer, &prompt).await?;
                        } else {
                            match handshake.login_with_jump(credential, jump_handle).await {
                                Ok(session) => {
                                    self.open(Some((connection, session)));
                                    layout = true;
                                }
                                Err(e) => {
                                    protocol::send(&mut writer, &Update::Form(Some(e))).await?
                                }
                            }
                        }
                    }
                    Request::Cancel => {
                        pending = None;
                        protocol::send(&mut writer, &Update::Form(None)).await?;
                    }
                    _ => return Err(io::ErrorKind::InvalidData.into()),
                }
            }
        };
        tokio::select! {result=reading=>result,result=serving=>result}
    }
}

#[cfg(windows)]
fn read_capped<R: std::io::Read>(mut reader: R, max_bytes: usize) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut truncated = false;
    let mut buf = [0u8; 4096];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let remain = max_bytes.saturating_sub(out.len());
                if remain > 0 {
                    out.extend_from_slice(&buf[..n.min(remain)]);
                }
                if n > remain {
                    truncated = true;
                }
            }
        }
    }
    (out, truncated)
}

#[cfg(windows)]
pub fn exec_local_command(command: &str, max_bytes: usize) -> Result<protocol::ExecResult, String> {
    use std::process::{Command, Stdio};
    let script = format!(
        "[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false); \
         $OutputEncoding=[System.Text.UTF8Encoding]::new($false); \
         {command}"
    );
    let (powershell, _) =
        crate::local::system_shells().map_err(|e| format!("无法定位 Windows 系统目录：{e}"))?;
    let mut cmd = Command::new(powershell);
    cmd.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        &script,
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("无法启动本机 PowerShell：{e}"))?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        stdout_pipe
            .map(|r| read_capped(r, max_bytes))
            .unwrap_or_default()
    });
    let err_handle = std::thread::spawn(move || {
        stderr_pipe
            .map(|r| read_capped(r, max_bytes))
            .unwrap_or_default()
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break Err("本机命令执行超时（>20s）。".to_owned());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => break Err(format!("等待命令结果失败：{e}")),
        }
    };
    let (out, out_trunc) = out_handle.join().unwrap_or_default();
    let (err, err_trunc) = err_handle.join().unwrap_or_default();
    let status = status?;
    Ok(protocol::ExecResult {
        stdout: String::from_utf8_lossy(&out).into_owned(),
        stderr: String::from_utf8_lossy(&err).into_owned(),
        exit_code: status.code(),
        truncated: out_trunc || err_trunc,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn embedded_transport_opens_a_form_and_ends_cleanly() {
        let (mut ui, backend) = tokio::io::duplex(64 * 1024);
        let mut host = Workspace::default();
        let client = async {
            assert!(matches!(
                protocol::receive::<Update>(&mut ui).await.unwrap(),
                Update::Form(None)
            ));
            protocol::send(&mut ui, &Request::End).await.unwrap();
        };
        time::timeout(Duration::from_secs(5), async {
            let (result, ()) = tokio::join!(host.serve(backend), client);
            result.unwrap();
        })
        .await
        .unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn tray_choice_restores_the_same_terminal_after_a_gap() {
        let mut ws = Workspace::default();
        for _ in 0..3 {
            ws.open(None)
        }
        ws.close(1);
        let menu = ws.tray_items();
        assert_eq!(menu.iter().map(|t| t.id).collect::<Vec<_>>(), vec![2, 3]);
        assert!(!ws.select(1));
        let screen = ws.sessions[0].screen.clone();
        assert!(ws.select(menu[0].id));
        assert!(Arc::ptr_eq(&screen, &ws.current().unwrap().screen));
        ws.close(2);
        assert_eq!(ws.active, Some(3));
        assert!(!ws.select(menu[0].id));
        assert_eq!(ws.active, Some(3));
    }

    #[tokio::test]
    async fn split_tracks_focus_pauses_offscreen_and_clears_on_close() {
        let mut ws = Workspace::default();
        for _ in 0..3 {
            ws.open(None);
        }
        let pair = protocol::Split {
            axis: protocol::SplitAxis::Vertical,
            first: 3,
            second: 1,
        };
        ws.set_split(Some(protocol::Split { first: 1, ..pair }));
        assert!(ws.split.is_none());
        ws.set_split(Some(pair));
        assert_eq!(ws.watched_session().unwrap().tab.id, 1);
        ws.select(2);
        assert!(ws.watched_session().is_none());
        ws.select(1);
        assert_eq!(ws.split, Some(pair));
        assert_eq!(ws.watched_session().unwrap().tab.id, 3);
        ws.last_active = ws.active.take();
        ws.resume();
        assert_eq!(ws.active, Some(1));
        ws.close(1);
        assert_eq!(ws.active, Some(3));
        assert!(ws.split.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn local_shells_use_absolute_system_paths() {
        let (powershell, cmd) = crate::local::system_shells().unwrap();
        assert!(cmd.is_absolute());
        assert!(
            cmd.to_string_lossy()
                .to_ascii_lowercase()
                .ends_with(r"\system32\cmd.exe")
        );
        assert_eq!(
            powershell,
            cmd.with_file_name(r"WindowsPowerShell\v1.0\powershell.exe")
        );
    }

    #[cfg(windows)]
    #[test]
    fn local_exec_command_returns_stdout_and_exit_code() {
        let res = exec_local_command("Write-Output 'easycatty-agent-ok'", 4096).unwrap();
        assert_eq!(res.exit_code, Some(0));
        assert!(res.stdout.contains("easycatty-agent-ok"));
        assert!(!res.truncated);
    }
}
