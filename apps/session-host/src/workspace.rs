use crate::{SharedTerminal, Terminal, demo_loop, ssh};
use protocol::{Connection, Input, Request, SessionId, Tab, Update};
use std::{io, sync::Arc, time::Duration};
use tokio::{
    net::windows::named_pipe::NamedPipeServer,
    sync::{Mutex, mpsc},
    task::JoinHandle,
    time,
};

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
    watched: Option<SessionId>,
    next: SessionId,
    transfers: crate::transfer::Queue,
    tunnels: crate::tunnels::Manager,
    metrics: Arc<std::sync::Mutex<crate::metrics::State>>,
}

impl Workspace {
    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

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

    pub fn watch(&mut self, id: Option<SessionId>) {
        self.watched =
            id.filter(|&w| Some(w) != self.active && self.sessions.iter().any(|s| s.tab.id == w));
    }

    fn current(&self) -> Option<&Session> {
        self.sessions.iter().find(|s| Some(s.tab.id) == self.active)
    }

    fn watched_session(&self) -> Option<&Session> {
        self.watched
            .filter(|&id| Some(id) != self.active)
            .and_then(|id| self.sessions.iter().find(|s| s.tab.id == id))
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
        if self.watched == Some(id) {
            self.watched = None;
        }
        if let Some(i) = self.sessions.iter().position(|s| s.tab.id == id) {
            self.sessions.remove(i);
            if self.active == Some(id) {
                self.active = self
                    .sessions
                    .get(i)
                    .or_else(|| self.sessions.last())
                    .map(|s| s.tab.id);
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

    pub async fn serve(&mut self, pipe: NamedPipeServer) -> io::Result<()> {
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
            enum Pending {
                Jump {
                    connection: Connection,
                    verified: ssh::Verified,
                },
                Target {
                    connection: Connection,
                    verified: ssh::Verified,
                    jump_handle: Option<Arc<russh::client::Handle<ssh::ServerPin>>>,
                },
            }
            let mut pending: Option<Pending> = None;
            let mut folders = tokio::task::JoinSet::<Update>::new();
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
                                self.transfers.start(id, target, link, plan, overwrite)
                            }
                            None => Err(protocol::files::Problem::Disconnected),
                        };
                        if let Err(error) = result {
                            protocol::send(&mut writer, &Update::FileError(error)).await?;
                        }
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
                        self.active = None;
                        self.watched = None;
                        layout = true;
                    }
                    Request::Select(id) => {
                        if self.select(id) {
                            pending = None;
                            if self.watched == Some(id) {
                                self.watched = None;
                            }
                        }
                        layout = true;
                    }
                    Request::Watch(opt) => {
                        self.watch(opt);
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
                        if let Some(jump) = connection.jump.clone() {
                            let reuse = self
                                .sessions
                                .iter()
                                .find(|s| {
                                    s.tab.online
                                        && s.tab
                                            .connection
                                            .as_ref()
                                            .is_some_and(|c| c.target == jump)
                                })
                                .and_then(|s| s.transport.clone());
                            if let Some(transport) = reuse {
                                match ssh::Verified::connect_via(
                                    &transport,
                                    connection.target.clone(),
                                )
                                .await
                                {
                                    Ok(verified) => {
                                        pending = Some(Pending::Target {
                                            connection,
                                            verified,
                                            jump_handle: None,
                                        });
                                        protocol::send(&mut writer, &Update::Password).await?;
                                    }
                                    Err(e) => {
                                        protocol::send(&mut writer, &Update::Form(Some(e))).await?
                                    }
                                }
                            } else {
                                match ssh::Verified::connect(jump.clone()).await {
                                    Ok(verified) => {
                                        pending = Some(Pending::Jump {
                                            connection,
                                            verified,
                                        });
                                        protocol::send(&mut writer, &Update::JumpPassword(jump))
                                            .await?;
                                    }
                                    Err(e) => {
                                        protocol::send(&mut writer, &Update::Form(Some(e))).await?
                                    }
                                }
                            }
                        } else {
                            match ssh::Verified::connect(connection.target.clone()).await {
                                Ok(verified) => {
                                    pending = Some(Pending::Target {
                                        connection,
                                        verified,
                                        jump_handle: None,
                                    });
                                    protocol::send(&mut writer, &Update::Password).await?;
                                }
                                Err(e) => {
                                    protocol::send(&mut writer, &Update::Form(Some(e))).await?
                                }
                            }
                        }
                    }
                    Request::Authenticate(credential) => {
                        match pending.take().ok_or(io::ErrorKind::InvalidData)? {
                            Pending::Jump {
                                connection,
                                verified,
                            } => match verified.authenticate_jump(credential).await {
                                Ok((jump_handle, transport)) => {
                                    match ssh::Verified::connect_via(
                                        &transport,
                                        connection.target.clone(),
                                    )
                                    .await
                                    {
                                        Ok(target_verified) => {
                                            pending = Some(Pending::Target {
                                                connection,
                                                verified: target_verified,
                                                jump_handle: Some(jump_handle),
                                            });
                                            protocol::send(&mut writer, &Update::Password).await?;
                                        }
                                        Err(e) => {
                                            protocol::send(&mut writer, &Update::Form(Some(e)))
                                                .await?;
                                        }
                                    }
                                }
                                Err(e) => {
                                    protocol::send(&mut writer, &Update::Form(Some(e))).await?;
                                }
                            },
                            Pending::Target {
                                connection,
                                verified,
                                jump_handle,
                            } => match verified.login_with_jump(credential, jump_handle).await {
                                Ok(session) => {
                                    self.open(Some((connection, session)));
                                    layout = true;
                                }
                                Err(e) => {
                                    protocol::send(&mut writer, &Update::Form(Some(e))).await?;
                                }
                            },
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

#[cfg(test)]
mod tests {
    use super::*;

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
    async fn watch_tracks_distinct_secondary_session_and_clears_on_close() {
        let mut ws = Workspace::default();
        ws.open(None);
        ws.open(None);
        assert_eq!(ws.active, Some(2));
        ws.watch(Some(2));
        assert_eq!(ws.watched, None);
        ws.watch(Some(1));
        assert_eq!(ws.watched, Some(1));
        ws.close(1);
        assert_eq!(ws.watched, None);
    }
}
