#![cfg_attr(windows, windows_subsystem = "windows")]

mod ai;
mod clipboard;
mod editor;
mod files;
mod hosts;
mod icons;
pub(crate) mod library;
mod monitor;
mod settings;
mod snippets;
mod ssh_config;
mod tabs;
mod terminal;
mod theme;
mod transfers;
mod tunnels;
#[cfg(test)]
mod ui_tests;
pub(crate) mod vault;

use gpui::{prelude::*, *};
use gpui_component::{
    Root, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputState},
};
use protocol::{Failure, Request, Screen, SessionId, Tab, Target, Update};
use std::{collections::HashMap, io};
use tokio::sync::mpsc;

// Preserve layout, authentication and disconnection events in order. The host
// only snapshots the active viewport and never holds a screen lock during IO.
async fn bridge(
    pipe: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    mut requests: mpsc::Receiver<Request>,
    updates: async_channel::Sender<Update>,
) -> io::Result<()> {
    let (mut reader, mut writer) = tokio::io::split(pipe);
    let read = async {
        loop {
            let update = protocol::receive(&mut reader).await?;
            if updates.send(update).await.is_err() {
                return Ok(());
            }
        }
    };
    let write = async {
        while let Some(request) = requests.recv().await {
            protocol::send(&mut writer, &request).await?;
        }
        Ok(())
    };
    tokio::select! { r = read => r, r = write => r }
}

enum Page {
    Form,
    Maintenance,
    Identities,
    Snippets,
    Tunnels,
    ImportSsh,
    PinChange(Target, Target),
    FirstKey(Target, bool),
    Waiting(&'static str),
    Password(Entity<InputState>),
    JumpPassword(Target, Entity<InputState>),
    Terminal(Screen),
    Ending(&'static str),
    Closed(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Drawer {
    QuickConnect,
    EditHost,
}

pub(crate) struct EasyCatty {
    page: Page,
    drawer: Option<Drawer>,
    tabs: Vec<Tab>,
    active: Option<SessionId>,
    tab_offset: usize,
    closing: Option<tabs::Close>,
    dialog_focus: FocusHandle,
    key_prompt_focus: FocusHandle,
    before_dialog: Option<FocusHandle>,
    authenticating: bool,
    book: hosts::Book,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    pin: Entity<InputState>,
    temporary_trust: Option<Target>,
    error: Option<&'static str>,
    last_failure: Option<Failure>,
    requests: mpsc::Sender<Request>,
    focus: FocusHandle,
    composition: String,
    selection: Option<clipboard::Selection>,
    paste: Option<(SessionId, String)>,
    grid_origin: Point<Pixels>,
    font_size: f32,
    search: Entity<InputState>,
    highlight: String,
    last_size: Option<protocol::Size>,
    files: HashMap<SessionId, [files::Pane; 2]>,
    browse_ticket: u64,
    jobs: Vec<protocol::files::Transfer>,
    queue_visible: bool,
    settings: Option<settings::Section>,
    settings_focus: Option<FocusHandle>,
    discard_model: bool,
    picker: Option<tabs::Picker>,
    picked: Option<SessionId>,
    picker_scroll: ScrollHandle,
    session_search: Entity<InputState>,
    find_visible: bool,
    transfer_view: bool,
    sidebar_width: Option<f32>,
    transfer_split: f32,
    local_first: bool,
    auto_files: bool,
    follow_directory: bool,
    snippets_visible: bool,
    tunnels: Vec<protocol::tunnels::Tunnel>,
    tunnels_visible: bool,
    tunnel_error: Option<String>,
    proposed: Option<(SessionId, Vec<protocol::files::Plan>, bool)>,
    split: Option<terminal::Split>,
    pending_split: Option<(terminal::SplitAxis, SessionId)>,
    split_frames: HashMap<SessionId, Screen>,
    split_sizes: HashMap<SessionId, protocol::Size>,
    keyword_highlight: bool,
    editor: Option<editor::RemoteEditor>,
    monitor: monitor::MonitorState,
    monitor_visible: bool,
    ai: ai::AiState,
    ai_visible: bool,
}

impl EasyCatty {
    pub(crate) fn new(_pid: u32, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tx, rx) = mpsc::channel(128);
        let (updates, events) = async_channel::bounded(3);
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            #[cfg(windows)]
            let _ = rt
                .block_on(async move { bridge(protocol::pipe::connect(_pid)?, rx, updates).await });
            #[cfg(unix)]
            rt.block_on(async move {
                // Keep the same bounded wire protocol without a socket or a second executable.
                let mut host = session_host::workspace::Workspace::default();
                let (ui, backend) = tokio::io::duplex(64 * 1024);
                tokio::select! {
                    _ = host.serve(backend) => {},
                    _ = bridge(ui, rx, updates) => {},
                }
            });
        });
        // Start IPC immediately, but don't touch the profile until the first frame.
        cx.defer_in(window, move |_, window, cx| {
            let load = cx.background_spawn(async { library::Library::local() });
            cx.spawn_in(window, async move |this, cx| {
                let db = load.await;
                if this.update_in(cx, |ui, _, _| ui.book.load(db)).is_err() {
                    return;
                }
                while let Ok(update) = events.recv().await {
                    if this
                        .update_in(cx, |ui, window, cx| ui.apply(update, window, cx))
                        .is_err()
                    {
                        return;
                    }
                }
                let _ = this.update_in(cx, |ui, window, cx| {
                    if matches!(ui.page, Page::Ending(_)) {
                        window.remove_window();
                    } else {
                        ui.disconnected(cx);
                    }
                });
            })
            .detach();
        });
        Self::with_requests(tx, Err("正在检查主机库…"), window, cx)
    }

    fn with_requests(
        tx: mpsc::Sender<Request>,
        db: library::Result<library::Library>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("查找输出")
                .validate(|s, _| s.len() <= 256 && !s.chars().any(char::is_control))
        });
        cx.subscribe(
            &search,
            |ui, _, ev: &gpui_component::input::InputEvent, cx| match ev {
                gpui_component::input::InputEvent::PressEnter { .. } => ui.find_text(true, cx),
                gpui_component::input::InputEvent::Change => {
                    ui.highlight.clear();
                    cx.notify();
                }
                _ => {}
            },
        )
        .detach();
        let session_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索别名、账号、地址或会话编号"));
        cx.subscribe_in(
            &session_search,
            window,
            |ui, _, ev: &gpui_component::input::InputEvent, w, cx| {
                match ev {
                    gpui_component::input::InputEvent::Change => {
                        ui.picked = None;
                        ui.picker_scroll.scroll_to_item(0);
                    }
                    gpui_component::input::InputEvent::PressEnter { .. } if ui.picker.is_some() => {
                        let ids = ui.filtered_sessions(cx);
                        if let Some(id) = ui.picked.or_else(|| match ids.as_slice() {
                            [only] => Some(*only),
                            _ => None,
                        }) {
                            ui.choose_session(id, w, cx);
                        }
                    }
                    _ => {}
                }
                cx.notify();
            },
        )
        .detach();
        let prefs = settings::Preferences::load();
        Self {
            settings: None,
            settings_focus: None,
            discard_model: false,
            picker: None,
            picked: None,
            picker_scroll: ScrollHandle::new(),
            session_search,
            find_visible: false,
            transfer_view: false,
            sidebar_width: None,
            transfer_split: 0.5,
            local_first: false,
            auto_files: prefs.auto_files,
            follow_directory: prefs.follow_directory,
            page: Page::Waiting("正在连接本机会话进程…"),
            drawer: None,
            tabs: vec![],
            active: None,
            tab_offset: 0,
            closing: None,
            dialog_focus: cx.focus_handle(),
            key_prompt_focus: cx.focus_handle(),
            before_dialog: None,
            authenticating: false,
            host: cx.new(|cx| InputState::new(window, cx).placeholder("主机名或 IP 地址")),
            port: cx.new(|cx| InputState::new(window, cx).default_value("22")),
            user: cx.new(|cx| InputState::new(window, cx).placeholder("登录用户名")),
            temporary_trust: None,
            pin: cx.new(|cx| {
                InputState::new(window, cx).placeholder("留空将在首次连接时获取 SHA256 指纹")
            }),
            book: {
                let mut book = hosts::Book::new(db, window, cx);
                book.compact = prefs.list;
                book
            },
            last_failure: None,
            requests: tx,
            error: None,
            focus: cx.focus_handle(),
            composition: String::new(),
            selection: None,
            paste: None,
            grid_origin: Point::default(),
            font_size: prefs.font_size,
            search,
            highlight: String::new(),
            last_size: None,
            files: HashMap::new(),
            browse_ticket: 0,
            jobs: vec![],
            queue_visible: false,
            snippets_visible: false,
            tunnels: vec![],
            tunnels_visible: false,
            tunnel_error: None,
            proposed: None,
            split: None,
            pending_split: None,
            split_frames: HashMap::new(),
            split_sizes: HashMap::new(),
            keyword_highlight: prefs.highlight,
            editor: None,
            monitor: monitor::MonitorState::default(),
            monitor_visible: false,
            ai: ai::AiState::new(window, cx),
            ai_visible: false,
        }
    }

    fn disconnected(&mut self, cx: &mut Context<Self>) {
        let reason = match &self.page {
            Page::Ending(_) => "会话已结束。",
            Page::Terminal(frame) if !frame.demo => "SSH 连接已断开，未自动重连。",
            _ => "与本机会话进程的连接已断开。",
        };
        self.book.reset_secret();
        self.error = None;
        self.composition.clear();
        self.closing = None;
        self.before_dialog = None;
        self.settings = None;
        self.picker = None;
        self.selection = None;
        self.paste = None;
        self.proposed = None;
        self.queue_visible = false;
        self.snippets_visible = false;
        self.tunnels.clear();
        self.tunnels_visible = false;
        self.tunnel_error = None;
        self.split = None;
        self.pending_split = None;
        self.split_frames.clear();
        self.split_sizes.clear();
        self.editor = None;
        self.monitor_visible = false;
        self.monitor.reset(None);
        self.ai_visible = false;
        self.retain_agent_chats(&[]);
        self.clear_ai_chat(cx);
        self.files.clear();
        self.tabs.clear();
        self.active = None;
        self.page = Page::Closed(reason);
        cx.notify();
    }

    fn apply(&mut self, update: Update, window: &mut Window, cx: &mut Context<Self>) {
        // A final in-flight frame must not reactivate input after the user chose End.
        if matches!(self.page, Page::Ending(_) | Page::Closed(_)) {
            return;
        }
        self.page = match update {
            Update::RestoreSplit(pair) => {
                self.split = Some(pair);
                return;
            }
            Update::Layout(tabs, active) => {
                let same_active = self.active == active
                    && self.current().is_some_and(|old| {
                        tabs.iter().any(|new| ai::history::same_session(old, new))
                    });
                if !same_active {
                    self.archive_agent_chat(cx);
                    self.reset_session_tools(window, cx);
                    self.selection = None;
                    self.paste = None;
                    self.highlight.clear();
                    self.search.update(cx, |f, cx| f.set_value("", window, cx));
                    self.proposed = None;
                    self.editor = None;
                    self.monitor.reset(active);
                    self.tunnels_visible = false;
                }
                self.retain_agent_chats(&tabs);
                self.files
                    .retain(|id, _| tabs.iter().any(|t| t.id == *id && t.online));
                if self.transfer_view && !active.is_some_and(|id| self.files.contains_key(&id)) {
                    self.transfer_view = false;
                }
                self.tabs = tabs;
                self.active = active;
                if self.current().is_some_and(|t| !t.online) {
                    self.monitor.reset(None);
                }
                self.last_size = None;
                self.split_sizes.clear();
                self.composition.clear();
                if let Some((axis, orig)) = self.pending_split.take()
                    && let Some(new_active) = active
                    && new_active != orig
                    && self.tabs.iter().any(|t| t.id == orig)
                {
                    self.set_split(
                        Some(terminal::Split {
                            axis,
                            first: orig,
                            second: new_active,
                        }),
                        cx,
                    );
                } else if let Some(pair) = self.split {
                    if ![pair.first, pair.second]
                        .iter()
                        .all(|id| self.tabs.iter().any(|t| t.id == *id))
                    {
                        self.split = None;
                    }
                    if self.split_other().is_none() {
                        self.split_frames.clear();
                    }
                }
                self.reveal_active(window);
                self.sync_tunnel_session();
                if self.authenticating {
                    self.authenticating = false;
                    self.drawer = None;
                    if self.current().is_some_and(|t| t.connection.is_some()) {
                        self.logged_in(cx);
                    }
                } else if !same_active
                    && let Some(connection) = self.current().and_then(|t| t.connection.clone())
                {
                    self.restore_target(&connection, window, cx);
                }
                cx.notify();
                return;
            }
            Update::Transfers(jobs) => {
                self.refresh_transfers(&jobs, cx);
                self.jobs = jobs;
                cx.notify();
                return;
            }
            Update::FileError(problem) => {
                self.error = Some(problem.message());
                cx.notify();
                return;
            }
            Update::Tunnels(list) => {
                self.tunnels = list;
                cx.notify();
                return;
            }
            Update::TunnelError(msg) => {
                self.tunnel_error = Some(msg);
                cx.notify();
                return;
            }
            Update::Folder(id, ticket, side, result) => {
                if self.agent_file_pending(id, ticket) {
                    self.agent_folder_result(result, cx);
                    return;
                }
                self.folder_result(id, ticket, side, result, window, cx);
                return;
            }
            Update::FileContent(id, ticket, result) => {
                if self.agent_file_pending(id, ticket) {
                    self.agent_file_result(result, cx);
                    return;
                }
                self.file_content_result(id, ticket, result, window, cx);
                return;
            }
            Update::FileSaved(id, ticket, result) => {
                if self.agent_file_pending(id, ticket) {
                    self.agent_saved_result(result, cx);
                    return;
                }
                self.file_saved_result(id, ticket, result, cx);
                return;
            }
            Update::Metrics(id, result) => {
                self.metrics_result(id, result, cx);
                return;
            }
            Update::CommandResult(id, ticket, result) => {
                self.ai_command_result(id, ticket, result, cx);
                return;
            }
            Update::Disconnected(id) => {
                self.forget_agent_chats(id);
                self.files.remove(&id);
                if self.active == Some(id) {
                    if matches!(self.picker, Some(tabs::Picker::Split(_))) {
                        self.picker = None;
                    }
                    self.reset_session_tools(window, cx);
                    self.monitor.reset(None);
                    self.paste = None;
                    self.proposed = None;
                    self.composition.clear();
                }
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.online = false;
                }
                cx.notify();
                return;
            }
            Update::Form(failure) => {
                self.temporary_trust = None;
                self.authenticating = false;
                self.active = None;
                self.book.reset_secret();
                self.error = failure.as_ref().map(|f| match f {
                    Failure::Invalid => "连接信息格式不正确。",
                    Failure::Untrusted => {
                        "服务器指纹与已知记录不符，连接已阻止。请先向管理员核对，不要直接替换。"
                    }
                    Failure::Unreachable => "无法建立 SSH 连接，请检查目标、端口和网络。",
                    Failure::Timeout => "连接超时，请稍后重试。",
                    Failure::Rejected => "服务器拒绝了登录，请检查账号或认证方式。",
                    Failure::KeyFile => {
                        "加密私钥不可用。请核对本机 OpenSSH 密钥路径及口令，未改用密码。"
                    }
                    Failure::SessionChannel => {
                        "认证已通过，但无法打开 SSH 会话通道。请检查服务器会话数限制。"
                    }
                    Failure::Pty => "认证已通过，但无法分配终端（PTY）。请检查账户的终端权限。",
                    Failure::Shell => {
                        "认证已通过，但无法启动交互式 Shell。请检查账户的登录 Shell。"
                    }
                });
                let retry_secret = matches!(failure, Some(Failure::Rejected | Failure::KeyFile))
                    && self.book.jump_host.is_none();
                if failure.is_some() {
                    self.last_failure = failure;
                    if self.drawer.is_none() {
                        self.drawer = Some(if self.book.is_saved() {
                            Drawer::EditHost
                        } else {
                            Drawer::QuickConnect
                        });
                    }
                }
                if self.book.library().is_err() {
                    Page::Maintenance
                } else {
                    if retry_secret {
                        self.book
                            .secret_input(window, cx)
                            .update(cx, |s, cx| s.focus(window, cx));
                    } else if self.drawer.is_some() {
                        self.host.update(cx, |s, cx| s.focus(window, cx));
                    }
                    Page::Form
                }
            }
            Update::HostKey { target, jump } => {
                self.authenticating = false;
                self.error = None;
                self.key_prompt_focus.focus(window);
                Page::FirstKey(target, jump)
            }
            Update::Password => {
                // Consume the permission once, only on the verified target challenge.
                self.book.auto_jump = None;
                let profile = self.book.auto_target.take();
                let waiting = matches!(self.page, Page::Waiting(_));
                let input = self
                    .book
                    .secret
                    .take()
                    .filter(|s| waiting && !s.read(cx).value().is_empty());
                let saved = waiting
                    && input.is_none()
                    && self
                        .saved_target(cx)
                        .is_some_and(|h| cfg!(windows) && h.remembered && Some(h.id) == profile);
                let submit = input.is_some() || saved;
                let password = input.unwrap_or_else(|| {
                    cx.new(|cx| {
                        InputState::new(window, cx)
                            .masked(true)
                            .placeholder("默认仅本次登录使用")
                    })
                });
                self.page = Page::Password(password.clone());
                if submit {
                    match self.authenticate(saved, cx) {
                        Ok(()) if matches!(self.page, Page::Waiting(_)) => return,
                        Err(e) => self.error = Some(e),
                        _ => {}
                    }
                }
                password.update(cx, |s, cx| s.focus(window, cx));
                Page::Password(password)
            }
            Update::JumpPassword(jump_target) => {
                let profile = self.book.auto_jump.take();
                let saved = matches!(self.page, Page::Waiting(_))
                    && self
                        .book
                        .selected_jump(&jump_target)
                        .is_some_and(|h| cfg!(windows) && h.remembered && Some(h.id) == profile);
                let password = cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(true)
                        .placeholder("输入跳板机登录凭据")
                });
                if saved {
                    self.page = Page::JumpPassword(jump_target.clone(), password.clone());
                    match self.authenticate_jump(true, cx) {
                        Ok(()) if matches!(self.page, Page::Waiting(_)) => return,
                        Err(e) => self.error = Some(e),
                        _ => {}
                    }
                }
                password.update(cx, |s, cx| s.focus(window, cx));
                Page::JumpPassword(jump_target, password)
            }
            Update::Frame(id, screen) => {
                if self.split.is_some_and(|s| s.first == id || s.second == id) {
                    self.split_frames.insert(id, screen.clone());
                }
                if self.active != Some(id) {
                    if self.split_other() == Some(id) {
                        cx.notify();
                    }
                    return;
                }
                if !matches!(self.page, Page::Terminal(_)) {
                    self.focus.focus(window);
                }
                Page::Terminal(screen)
            }
        };
        if let Page::Terminal(frame) = &self.page
            && !frame.demo
            && let Some(id) = self.live_id()
        {
            if self.monitor.session != Some(id) {
                self.monitor.reset(Some(id));
            }
            self.start_monitor_loop(cx);
            if self.current().is_some_and(|t| t.connection.is_some()) {
                self.sync_remote_directory(id, window, cx);
            }
        }
        cx.notify();
    }

    fn submit(&mut self, request: Request, status: &'static str, cx: &mut Context<Self>) {
        if matches!(request, Request::Cancel) {
            self.book.reset_secret();
        }
        let ending = matches!(request, Request::End);
        let auth = matches!(request, Request::Authenticate(_));
        if self.requests.try_send(request).is_ok() {
            self.selection = None;
            self.paste = None;
            self.authenticating = auth;
            self.archive_agent_chat(cx);
            self.active = None;
            self.clear_ai_chat(cx);
            self.transfer_view = false;
            self.error = None;
            self.page = if ending {
                Page::Ending(status)
            } else {
                Page::Waiting(status)
            };
        } else {
            self.error = Some("会话进程暂不可用，请重试。");
        }
        cx.notify();
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        if self.drawer == Some(Drawer::EditHost)
            && self.book.pin_change(&self.target(cx)).is_none()
            && let Err(e) = self.save_host(false, cx)
        {
            self.error = Some(e);
            cx.notify();
            return;
        }
        self.start_connect(cx);
    }

    pub(crate) fn start_connect(&mut self, cx: &mut Context<Self>) {
        let target = self.target(cx);
        if let Some(old) = self.book.pin_change(&target) {
            self.error = None;
            self.page = Page::PinChange(old, target);
            cx.notify();
            return;
        }
        if let Err(error) = target
            .validate_profile()
            .and_then(|_| self.book.check_identity(&target))
            .and_then(|_| self.book.library()?.check_pin(&target))
            .and_then(|_| {
                if let Some(jump) = self.book.jump_target() {
                    jump.validate_profile()?;
                    self.book.library()?.check_pin(&jump)?;
                }
                Ok(())
            })
        {
            self.error = Some(error);
            cx.notify();
            return;
        }
        let connection = self.connection(target);
        let profile = connection.profile;
        self.submit(Request::Connect(connection), "正在核对服务器身份…", cx);
        if self.error.is_none() {
            self.book.auto_target = profile;
            self.book.auto_jump = self.book.jump_host;
        }
    }

    pub(crate) fn open_quick_connect(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.queue_visible = false;
        self.page = Page::Form;
        self.select_host(0, w, cx);
        self.drawer = Some(Drawer::QuickConnect);
        cx.notify();
    }

    pub(crate) fn open_new_host(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.queue_visible = false;
        self.page = Page::Form;
        self.select_host(0, w, cx);
        self.drawer = Some(Drawer::EditHost);
        cx.notify();
    }

    pub(crate) fn open_edit_host(&mut self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        self.queue_visible = false;
        self.page = Page::Form;
        self.select_host(id, w, cx);
        self.drawer = Some(Drawer::EditHost);
        cx.notify();
    }

    pub(crate) fn connect_saved_host(&mut self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        self.queue_visible = false;
        self.page = Page::Form;
        self.select_host(id, w, cx);
        self.drawer = Some(Drawer::EditHost);
        self.start_connect(cx);
    }

    pub(crate) fn close_drawer(&mut self, cx: &mut Context<Self>) {
        self.book.reset_secret();
        self.drawer = None;
        self.error = None;
        cx.notify();
    }

    pub(crate) fn open_local_terminal(&mut self, cx: &mut Context<Self>) {
        if !self.composition.is_empty() {
            self.error = Some("请先完成或取消当前输入法组词。");
            cx.notify();
            return;
        }
        self.queue_visible = false;
        self.drawer = None;
        self.submit(Request::Local, "正在启动本地终端…", cx);
    }

    pub(crate) fn open_quick_prefill(
        &mut self,
        q: ssh_config::QuickTarget,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_quick_connect(w, cx);
        self.host.update(cx, |s, cx| s.set_value(q.host, w, cx));
        self.port
            .update(cx, |s, cx| s.set_value(q.port.to_string(), w, cx));
        if !q.user.is_empty() {
            self.user.update(cx, |s, cx| s.set_value(q.user, w, cx));
        }
        self.user.update(cx, |s, cx| s.focus(w, cx));
        cx.notify();
    }

    fn login(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.error = self.authenticate(false, cx).err();
        cx.notify();
    }

    fn authenticate_jump(&mut self, saved: bool, cx: &mut Context<Self>) -> library::Result<()> {
        let Page::JumpPassword(jump_target, input) = &self.page else {
            return Ok(());
        };
        jump_target.validate()?;
        self.book.library()?.check_pin(jump_target)?;
        let jump_host = self
            .book
            .selected_jump(jump_target)
            .ok_or("跳板机已变化，请重新连接。")?;
        if jump_host.identity.is_some() && self.book.identity_by_id(jump_host.identity).is_none() {
            return Err("跳板机身份缺失，请重新选择身份。");
        }
        let key_path = self
            .book
            .identity_by_id(jump_host.identity)
            .map(|i| i.key_path.clone())
            .unwrap_or_default();
        let secret = if saved {
            let sealed = self.book.library()?.secret(jump_host)?;
            vault::open(jump_host, &sealed)?
        } else {
            input.read(cx).value().to_string()
        };
        if secret.is_empty() || secret.len() > 4096 {
            return Err("请输入跳板机登录密码或私钥口令。");
        }
        let cred = if key_path.is_empty() {
            protocol::Credential::Password(secret)
        } else {
            protocol::Credential::EncryptedKey {
                path: key_path,
                passphrase: secret,
            }
        };
        self.submit(
            Request::Authenticate(cred),
            "正在认证跳板机并连接目标主机…",
            cx,
        );
        Ok(())
    }
}

fn field(label: &'static str, state: &Entity<InputState>, index: isize) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .debug_selector(|| label.into())
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(theme::p().text_muted))
                .child(label),
        )
        .child(Input::new(state).tab_index(index))
}

impl Render for EasyCatty {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let workspace = self.workspace(window, cx);
        let Some(action) = self.closing else {
            return workspace;
        };
        if !self.dialog_focus.contains_focused(window, cx) {
            self.before_dialog = window.focused(cx);
            self.dialog_focus.focus(window);
        }
        div()
            .size_full()
            .relative()
            .child(workspace)
            .child(self.exit_panel(action, cx))
    }
}

impl EasyCatty {
    fn auth_overlay(&self) -> bool {
        matches!(
            self.page,
            Page::FirstKey(..) | Page::Password(_) | Page::JumpPassword(..) | Page::PinChange(..)
        ) || (self.drawer.is_some() && matches!(self.page, Page::Waiting(_)))
    }

    fn workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if let Some(section) = self.settings {
            let panel = self.settings_panel(section, cx);
            return self.shell(window, cx, panel);
        }
        if self.picker.is_some() {
            let panel = self.session_picker(cx);
            return self.shell(window, cx, panel);
        }
        if self.proposed.is_some() || self.queue_visible {
            let panel = self.transfer_panel(cx);
            if matches!(self.page, Page::Terminal(_)) {
                return self
                    .terminal(window, cx)
                    .relative()
                    .capture_key_down(cx.listener(|ui, event: &KeyDownEvent, w, cx| {
                        if ui.closing.is_some() {
                            return;
                        }
                        if event.keystroke.key == "escape" {
                            if ui.proposed.take().is_none() {
                                ui.queue_visible = false;
                                ui.error = None;
                            }
                            ui.restore_focus(w, cx);
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }))
                    .child(theme::scrim().child(panel));
            }
            return self.shell(window, cx, panel);
        }
        if self.tunnels_visible && matches!(self.page, Page::Terminal(_)) {
            let panel = self.terminal_tunnels_overlay(cx);
            return self.shell(window, cx, panel);
        }
        if self.editor.is_some() && matches!(self.page, Page::Terminal(_)) {
            let panel = self.editor_panel(cx);
            return self.shell(window, cx, panel);
        }
        if let Some((id, text)) = &self.paste {
            let panel = self.paste_panel(*id, text, cx);
            return self.shell(window, cx, panel);
        }
        if matches!(self.page, Page::Terminal(_)) {
            let dialog = self.delete_dialog(cx);
            return self
                .terminal(window, cx)
                .relative()
                .when_some(dialog, |d, dialog| d.child(dialog));
        }
        let body = match &self.page {
            Page::Form => div()
                .size_full()
                .flex()
                .child(self.nav_rail(cx))
                .child(self.host_hub(window, cx)),
            Page::Maintenance => div()
                .size_full()
                .flex()
                .child(self.nav_rail(cx))
                .child(self.workspace_page("备份、恢复与诊断", self.maintenance(cx))),
            Page::Identities => div()
                .size_full()
                .flex()
                .child(self.nav_rail(cx))
                .child(self.workspace_page("身份与密钥", self.identity_panel(cx))),
            Page::Snippets => div()
                .size_full()
                .flex()
                .child(self.nav_rail(cx))
                .child(self.workspace_page("命令片段", self.snippets_panel(cx))),
            Page::Tunnels => div()
                .size_full()
                .flex()
                .child(self.nav_rail(cx))
                .child(self.workspace_page("端口转发", self.tunnels_panel(cx))),
            Page::ImportSsh => div()
                .size_full()
                .flex()
                .child(self.nav_rail(cx))
                .child(self.workspace_page("导入 OpenSSH 配置", self.ssh_import_panel(cx))),
            Page::FirstKey(target, jump) => self.first_key_panel(target, *jump, cx),
            Page::PinChange(old, new) => {
                let mut card = theme::card_chrome(520.).child(self.pin_panel(old, new, cx));
                if let Some(error) = self.error {
                    card = card.child(theme::alert(error));
                }
                Self::centered(card)
            }
            Page::Password(password) => {
                let p = theme::p();
                let secret_label = self.book.secret_label();
                let mut card = theme::card_chrome(464.)
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icons::icon("server", 18., p.accent_text))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!(
                                        "{}@{}:{}",
                                        self.user.read(cx).value(),
                                        self.host.read(cx).value(),
                                        self.port.read(cx).value()
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgba(p.success_border))
                                    .bg(rgba(p.success_bg))
                                    .text_xs()
                                    .text_color(rgb(p.success_text))
                                    .child(icons::icon("shield", 13., p.success_text))
                                    .child("指纹已核实"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .debug_selector(move || secret_label.into())
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(p.text_muted))
                                    .child(secret_label),
                            )
                            .child(Styled::h(
                                Input::new(password).tab_index(0).mask_toggle(),
                                px(36.),
                            )),
                    )
                    .child(self.credential_actions(cx))
                    .child(
                        div()
                            .pt_2()
                            .border_t_1()
                            .border_color(rgb(theme::p().border_subtle))
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("cancel")
                                    .ghost()
                                    .h(px(34.))
                                    .label("取消")
                                    .on_click(cx.listener(|ui, _, _, cx| {
                                        ui.submit(Request::Cancel, "正在取消…", cx);
                                    })),
                            )
                            .child(
                                Button::new("login")
                                    .debug_selector(|| format!("login-{}", self.tabs.len()))
                                    .h(px(34.))
                                    .primary()
                                    .label("登录")
                                    .on_click(cx.listener(Self::login)),
                            ),
                    );
                if let Some(error) = self.error {
                    card = card.child(theme::alert(error));
                }
                Self::centered(card)
            }
            Page::JumpPassword(jump_target, password) => {
                let jump_host = self.book.selected_jump(jump_target);
                let key_mode = jump_host
                    .and_then(|h| self.book.identity_by_id(h.identity))
                    .is_some_and(|i| !i.key_path.is_empty());
                let has_saved = cfg!(windows) && jump_host.is_some_and(|h| h.remembered);
                let mut card = theme::card_chrome(500.)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(rgba(theme::p().info_bg))
                            .border_1()
                            .border_color(rgba(theme::p().accent_border))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(theme::p().info))
                                    .child(theme::dot(theme::p().info))
                                    .child("跳板机指纹已核实 · 第 1/2 步"),
                            )
                            .child(
                                div()
                                    .font_family(crate::theme::MONO)
                                    .text_xs()
                                    .text_color(rgb(theme::p().text))
                                    .child(format!(
                                        "{}@{}:{}",
                                        jump_target.user, jump_target.host, jump_target.port
                                    )),
                            ),
                    )
                    .child(field(
                        if key_mode {
                            "跳板机私钥口令"
                        } else {
                            "跳板机登录密码"
                        },
                        password,
                        0,
                    ))
                    .when(has_saved, |col| {
                        col.child(
                            div().flex().items_center().gap_2().child(
                                Button::new("use-jump-saved")
                                    .xsmall()
                                    .label("使用跳板机已记凭据")
                                    .on_click(cx.listener(|ui, _, _, cx| {
                                        ui.error = ui.authenticate_jump(true, cx).err();
                                        cx.notify();
                                    })),
                            ),
                        )
                    })
                    .child(
                        div()
                            .pt_2()
                            .border_t_1()
                            .border_color(rgb(theme::p().border_subtle))
                            .flex()
                            .justify_between()
                            .child(
                                Button::new("cancel-jump")
                                    .h(px(34.))
                                    .label("返回")
                                    .on_click(cx.listener(|ui, _, _, cx| {
                                        ui.submit(Request::Cancel, "正在取消…", cx);
                                    })),
                            )
                            .child(
                                Button::new("login-jump")
                                    .h(px(34.))
                                    .primary()
                                    .label("认证跳板机并继续")
                                    .on_click(cx.listener(|ui, _, _, cx| {
                                        ui.error = ui.authenticate_jump(false, cx).err();
                                        cx.notify();
                                    })),
                            ),
                    );
                if let Some(error) = self.error {
                    card = card.child(theme::alert(error));
                }
                Self::centered(card)
            }
            Page::Waiting(label) | Page::Ending(label) => Self::centered(
                theme::card_chrome(400.).child(
                    div()
                        .py_4()
                        .flex()
                        .items_center()
                        .gap_3()
                        .text_sm()
                        .text_color(rgb(theme::p().text_muted))
                        .child(theme::dot(theme::p().accent))
                        .child(*label),
                ),
            ),
            Page::Closed(reason) => Self::centered(
                theme::card_chrome(440.)
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("会话已结束"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(theme::p().text_muted))
                            .child(*reason),
                    )
                    .child(
                        div().flex().justify_end().child(
                            Button::new("close")
                                .small()
                                .primary()
                                .label("关闭窗口")
                                .on_click(|_, window, _| window.remove_window()),
                        ),
                    ),
            ),
            Page::Terminal(_) => unreachable!(),
        };
        if self.auth_overlay() {
            let hub = div()
                .size_full()
                .flex()
                .child(self.nav_rail(cx))
                .child(self.host_hub(window, cx));
            return self.shell(window, cx, hub).relative().child(
                theme::scrim()
                    .on_action(cx.listener(|ui, _: &gpui_component::input::Enter, _, cx| {
                        cx.stop_propagation();
                        if ui.closing.is_some() {
                            return;
                        }
                        ui.error = match ui.page {
                            Page::Password(_) => ui.authenticate(false, cx).err(),
                            Page::JumpPassword(..) => ui.authenticate_jump(false, cx).err(),
                            _ => return,
                        };
                        cx.notify();
                    }))
                    .on_action(cx.listener(|ui, _: &gpui_component::input::Escape, _, cx| {
                        if ui.closing.is_none()
                            && matches!(ui.page, Page::Password(_) | Page::JumpPassword(..))
                        {
                            ui.submit(Request::Cancel, "正在取消…", cx);
                        }
                    }))
                    .child(body),
            );
        }
        let shell = self.shell(window, cx, body);
        if let (Page::Form, Some(mode)) = (&self.page, self.drawer) {
            let secret = self.book.secret_input(window, cx);
            shell
                .relative()
                .child(self.connection_panel(mode, &secret, window, cx))
        } else {
            shell
        }
    }

    fn shell(&self, window: &Window, cx: &mut Context<Self>, body: Div) -> Div {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::p().canvas))
            .text_color(rgb(theme::p().text))
            .child(self.tab_bar(window, cx))
            .child(div().flex_1().min_h_0().child(body))
    }

    fn centered(card: Div) -> Div {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(card)
    }

    fn workspace_page(&self, title: &'static str, content: Div) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(rgb(theme::p().canvas))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(56.))
                    .flex_shrink_0()
                    .px_6()
                    .bg(rgb(theme::p().canvas))
                    .border_b_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::p().text))
                            .child(title),
                    ),
            )
            .child(
                div()
                    .id("workspace-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_6()
                    .child(
                        div()
                            .max_w(px(1080.))
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(content)
                            .when_some(self.error, |col, e| col.child(theme::alert(e))),
                    ),
            )
    }
}

pub(crate) fn init(cx: &mut App) {
    gpui_component::init(cx);
    theme::apply(cx);
    // Terminal Tab must take precedence over the form's focus navigation.
    let ctx = Some("EasyCattyTerminal");
    cx.bind_keys([
        KeyBinding::new("tab", terminal::SendTab, ctx),
        KeyBinding::new("ctrl-shift-f", terminal::FocusSearch, ctx),
        KeyBinding::new("ctrl-shift-c", clipboard::CopySelection, ctx),
        KeyBinding::new("ctrl-v", clipboard::PasteText, ctx),
        KeyBinding::new("ctrl-shift-v", clipboard::PasteText, ctx),
        KeyBinding::new(
            "shift-enter",
            gpui_component::input::Enter { secondary: true },
            Some("AiPrompt"),
        ),
    ]);
}

fn main() {
    #[cfg(windows)]
    let Some(pid) = std::env::args().nth(1).and_then(|s| s.parse::<u32>().ok()) else {
        // Double-clicking desktop.exe starts the host, which launches its own UI child.
        if let Ok(path) = std::env::current_exe() {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let _ = std::process::Command::new(path.with_file_name("session-host.exe"))
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
        return;
    };
    #[cfg(unix)]
    let pid = std::process::id();
    #[cfg(windows)]
    if protocol::pipe::verify_host_image(pid).is_err() {
        std::process::exit(2);
    }
    Application::new()
        .with_assets(icons::Assets)
        .run(move |cx| {
            init(cx);
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(1200.), px(760.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(900.), px(580.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("EasyCatty".into()),
                    appears_transparent: cfg!(windows),
                    ..Default::default()
                }),
                ..Default::default()
            };
            cx.open_window(options, move |window, cx| {
                let view = cx.new(|cx| EasyCatty::new(pid, window, cx));
                let weak = view.downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    weak.update(cx, |ui, cx| ui.request_exit(cx))
                        .unwrap_or(true)
                });
                cx.new(|cx| Root::new(view, window, cx))
            })
            .expect("Cannot open EasyCatty window");
            cx.activate(true);
        });
}
