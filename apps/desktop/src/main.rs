#![cfg_attr(windows, windows_subsystem = "windows")]

mod clipboard;
mod editor;
mod files;
mod hosts;
mod icons;
pub(crate) mod library;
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
    authenticating: bool,
    book: hosts::Book,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    pin: Entity<InputState>,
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
    files: Option<[files::Pane; 2]>,
    browse_ticket: u64,
    jobs: Vec<protocol::files::Transfer>,
    queue_visible: bool,
    snippets_visible: bool,
    tunnels: Vec<protocol::tunnels::Tunnel>,
    tunnels_visible: bool,
    tunnel_error: Option<String>,
    proposed: Option<(SessionId, protocol::files::Plan, bool)>,
    split: Option<terminal::Split>,
    pending_split: Option<(terminal::SplitAxis, SessionId)>,
    split_frames: HashMap<SessionId, Screen>,
    split_sizes: HashMap<SessionId, protocol::Size>,
    keyword_highlight: bool,
    editor: Option<editor::RemoteEditor>,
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
        Self {
            page: Page::Waiting("正在连接本机会话进程…"),
            drawer: None,
            tabs: vec![],
            active: None,
            tab_offset: 0,
            closing: None,
            authenticating: false,
            host: cx.new(|cx| InputState::new(window, cx).placeholder("主机名或 IP 地址")),
            port: cx.new(|cx| InputState::new(window, cx).default_value("22")),
            user: cx.new(|cx| InputState::new(window, cx).placeholder("登录用户名")),
            pin: cx.new(|cx| InputState::new(window, cx).placeholder("SHA256:…")),
            book: hosts::Book::new(db, window, cx),
            last_failure: None,
            requests: tx,
            error: None,
            focus: cx.focus_handle(),
            composition: String::new(),
            selection: None,
            paste: None,
            grid_origin: Point::default(),
            font_size: 16.,
            search,
            highlight: String::new(),
            last_size: None,
            files: None,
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
            keyword_highlight: true,
            editor: None,
        }
    }

    fn disconnected(&mut self, cx: &mut Context<Self>) {
        let reason = match &self.page {
            Page::Ending(_) => "会话已结束。",
            Page::Terminal(frame) if !frame.demo => "SSH 连接已断开，未自动重连。",
            _ => "与本机会话进程的连接已断开。",
        };
        self.error = None;
        self.composition.clear();
        self.closing = None;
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
            Update::Layout(tabs, active) => {
                let same_active = self.active == active && active.is_some();
                self.selection = None;
                self.paste = None;
                self.highlight.clear();
                self.search.update(cx, |f, cx| f.set_value("", window, cx));
                if !same_active {
                    self.files = None;
                    self.proposed = None;
                    self.editor = None;
                }
                self.queue_visible = false;
                self.tunnels_visible = false;
                self.tabs = tabs;
                self.active = active;
                self.last_size = None;
                self.split_sizes.clear();
                self.composition.clear();
                if let Some((axis, orig)) = self.pending_split.take()
                    && let Some(new_active) = active
                    && new_active != orig
                    && self.tabs.iter().any(|t| t.id == orig)
                {
                    self.split = Some(terminal::Split {
                        axis,
                        first: orig,
                        second: new_active,
                    });
                    let _ = self.requests.try_send(Request::Watch(Some(orig)));
                } else if let Some(split) = self.split {
                    let has_first = self.tabs.iter().any(|t| t.id == split.first);
                    let has_second = self.tabs.iter().any(|t| t.id == split.second);
                    let active_in_split =
                        active == Some(split.first) || active == Some(split.second);
                    if !has_first || !has_second || !active_in_split {
                        self.split = None;
                        self.split_frames.clear();
                        let _ = self.requests.try_send(Request::Watch(None));
                    } else if let Some(other) = self.split_other() {
                        let _ = self.requests.try_send(Request::Watch(Some(other)));
                    }
                }
                self.reveal_active(window);
                self.sync_tunnel_session();
                if self.authenticating {
                    self.authenticating = false;
                    if self.current().is_some_and(|t| t.connection.is_some()) {
                        self.logged_in(cx);
                    }
                } else if let Some(connection) = self.current().and_then(|t| t.connection.clone()) {
                    self.restore_target(&connection, window, cx);
                }
                cx.notify();
                return;
            }
            Update::Transfers(jobs) => {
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
                self.folder_result(id, ticket, side, result, window, cx);
                return;
            }
            Update::FileContent(id, ticket, result) => {
                self.file_content_result(id, ticket, result, window, cx);
                return;
            }
            Update::FileSaved(id, ticket, result) => {
                self.file_saved_result(id, ticket, result, cx);
                return;
            }
            Update::Disconnected(id) => {
                if self.active == Some(id) {
                    self.paste = None;
                    self.files = None;
                    self.proposed = None;
                    self.editor = None;
                    self.composition.clear();
                }
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.online = false;
                }
                cx.notify();
                return;
            }
            Update::Form(failure) => {
                self.authenticating = false;
                self.active = None;
                self.book.remember = false;
                self.book.pending = None;
                self.error = failure.as_ref().map(|f| match f {
                    Failure::Invalid => "连接信息格式不正确。",
                    Failure::Untrusted => "主机指纹不匹配，已停止连接。请通过可信渠道核对。",
                    Failure::Unreachable => "无法建立 SSH 连接，请检查目标、端口和网络。",
                    Failure::Timeout => "连接超时，请稍后重试。",
                    Failure::Rejected => "服务器拒绝了登录，请检查账号或认证方式。",
                    Failure::KeyFile => {
                        "加密私钥不可用。请核对本机 OpenSSH 密钥路径及口令，未改用密码。"
                    }
                    Failure::Shell => "服务器未接受交互终端请求。",
                });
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
                    if self.drawer.is_some() {
                        self.host.update(cx, |s, cx| s.focus(window, cx));
                    }
                    Page::Form
                }
            }
            Update::Password => {
                let password = cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(true)
                        .placeholder("默认仅本次登录使用")
                });
                password.update(cx, |s, cx| s.focus(window, cx));
                Page::Password(password)
            }
            Update::JumpPassword(jump_target) => {
                let password = cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(true)
                        .placeholder("输入跳板机登录凭据")
                });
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
        cx.notify();
    }

    fn submit(&mut self, request: Request, status: &'static str, cx: &mut Context<Self>) {
        let ending = matches!(request, Request::End);
        let auth = matches!(request, Request::Authenticate(_));
        if self.requests.try_send(request).is_ok() {
            self.selection = None;
            self.paste = None;
            self.authenticating = auth;
            self.active = None;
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

    fn connect(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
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
            .validate()
            .and_then(|_| self.book.check_identity(&target))
            .and_then(|_| self.book.library()?.check_pin(&target))
        {
            self.error = Some(error);
            cx.notify();
            return;
        }
        self.submit(
            Request::Connect(self.connection(target)),
            "正在核对服务器身份…",
            cx,
        );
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
        self.pin.update(cx, |s, cx| s.focus(w, cx));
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
        let jump_host = self.book.host_by_target(jump_target).cloned();
        let key_path = jump_host
            .as_ref()
            .and_then(|h| self.book.identity_by_id(h.identity))
            .map(|i| i.key_path.clone())
            .unwrap_or_default();
        let secret = if saved {
            let h = jump_host.as_ref().ok_or("找不到跳板机主机记录。")?;
            let sealed = self.book.library()?.secret(h)?;
            vault::open(h, &sealed)?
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
        if let Some(action) = self.closing {
            let panel = self.exit_panel(action, cx);
            return self.shell(window, cx, panel).into_any_element();
        }
        if self.proposed.is_some() || (self.queue_visible && matches!(self.page, Page::Terminal(_)))
        {
            let panel = self.transfer_panel(cx);
            return self.shell(window, cx, panel).into_any_element();
        }
        if self.tunnels_visible && matches!(self.page, Page::Terminal(_)) {
            let panel = self.terminal_tunnels_overlay(cx);
            return self.shell(window, cx, panel).into_any_element();
        }
        if self.editor.is_some() && matches!(self.page, Page::Terminal(_)) {
            let panel = self.editor_panel(cx);
            return self.shell(window, cx, panel).into_any_element();
        }
        if let Some((id, text)) = &self.paste {
            let panel = self.paste_panel(*id, text, cx);
            return self.shell(window, cx, panel).into_any_element();
        }
        if matches!(self.page, Page::Terminal(_)) {
            return self.terminal(window, cx).into_any_element();
        }
        if self.queue_visible {
            let body = div()
                .size_full()
                .flex()
                .child(self.nav_rail(cx))
                .child(self.workspace_page("传输队列", self.transfer_queue_view(cx)));
            return self.shell(window, cx, body).into_any_element();
        }
        let body = match &self.page {
            Page::Form => div()
                .size_full()
                .flex()
                .child(self.nav_rail(cx))
                .child(self.host_hub(window, cx))
                .when_some(self.drawer, |row, mode| {
                    row.child(self.drawer_panel(mode, cx))
                }),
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
            Page::PinChange(old, new) => {
                let mut card = theme::card_chrome(520.).child(self.pin_panel(old, new, cx));
                if let Some(error) = self.error {
                    card = card.child(theme::alert(error));
                }
                Self::centered(card)
            }
            Page::Password(password) => {
                let mut card = theme::card_chrome(480.)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(rgba(theme::p().success_bg))
                            .border_1()
                            .border_color(rgba(theme::p().success_border))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(theme::p().success_text))
                                    .child(theme::dot(theme::p().success))
                                    .child("主机指纹已核实"),
                            )
                            .child(
                                div()
                                    .font_family(crate::theme::MONO)
                                    .text_xs()
                                    .text_color(rgb(theme::p().text))
                                    .child(format!(
                                        "{}@{}:{}",
                                        self.user.read(cx).value(),
                                        self.host.read(cx).value(),
                                        self.port.read(cx).value()
                                    )),
                            ),
                    )
                    .child(field(self.book.secret_label(), password, 0))
                    .child(self.credential_actions(cx))
                    .child(
                        div()
                            .pt_2()
                            .border_t_1()
                            .border_color(rgb(theme::p().border_subtle))
                            .flex()
                            .justify_between()
                            .child(Button::new("cancel").small().label("返回").on_click(
                                cx.listener(|ui, _, _, cx| {
                                    ui.submit(Request::Cancel, "正在取消…", cx);
                                }),
                            ))
                            .child(
                                Button::new("login")
                                    .debug_selector(|| format!("login-{}", self.tabs.len()))
                                    .small()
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
                let jump_host = self.book.host_by_target(jump_target);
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
                            .child(Button::new("cancel-jump").small().label("返回").on_click(
                                cx.listener(|ui, _, _, cx| {
                                    ui.submit(Request::Cancel, "正在取消…", cx);
                                }),
                            ))
                            .child(
                                Button::new("login-jump")
                                    .small()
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
        self.shell(window, cx, body).into_any_element()
    }
}

impl EasyCatty {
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
            .bg(rgb(theme::p().canvas))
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
                            .text_base()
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

    fn drawer_panel(&self, mode: Drawer, cx: &mut Context<Self>) -> Div {
        let quick = mode == Drawer::QuickConnect;
        let heading = if quick {
            "快速连接".to_owned()
        } else if let Some(name) = self.book.selected_name() {
            format!("编辑 · {name}")
        } else {
            "新建主机".to_owned()
        };
        let icon_name = if quick { "bolt" } else { "server" };
        let badge = if quick {
            ("临时会话", theme::p().info, theme::p().info_bg)
        } else if self.book.is_saved() {
            ("已保存", theme::p().success_text, theme::p().success_bg)
        } else {
            ("新建", theme::p().accent_text, theme::p().accent_bg)
        };
        div()
            .w(px(396.))
            .h_full()
            .flex_shrink_0()
            .bg(rgb(theme::p().surface))
            .border_l_1()
            .border_color(rgb(theme::p().border))
            .shadow_lg()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(56.))
                    .flex_shrink_0()
                    .px_4()
                    .bg(rgb(theme::p().surface))
                    .border_b_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icons::icon(icon_name, 15., theme::p().accent_text))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::p().text))
                                    .child(heading),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(theme::pill(badge.0, badge.1, badge.2))
                            .child(
                                div()
                                    .id("close-drawer")
                                    .w(px(26.))
                                    .h(px(26.))
                                    .rounded_md()
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|s| s.bg(rgb(theme::p().elevated)))
                                    .child(icons::icon("win-close", 12., theme::p().text_muted))
                                    .on_click(cx.listener(|ui, _, _, cx| ui.close_drawer(cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .id("connection-form")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        theme::section_card()
                            .child(theme::section_label("连接目标"))
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(field("主机地址", &self.host, 0).flex_1())
                                    .child(field("端口", &self.port, 1).w(px(82.))),
                            )
                            .child(field("用户名", &self.user, 2))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(theme::p().text_muted))
                                            .child("认证身份"),
                                    )
                                    .child(self.identity_button(cx)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(theme::p().text_muted))
                                            .child("跳板机（Jump Host）"),
                                    )
                                    .child(self.jump_host_button(cx)),
                            )
                            .child(field("可信主机指纹", &self.pin, 3))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(rgb(theme::p().text_dim))
                                    .child(icons::icon("shield", 12., theme::p().text_dim))
                                    .child("需独立核实指纹，通过后才使用凭据"),
                            ),
                    )
                    .when(!quick, |col| {
                        col.child(
                            theme::section_card()
                                .child(theme::section_label("归档与标签"))
                                .child(field("主机名称", &self.book.name, 4))
                                .child(
                                    div()
                                        .flex()
                                        .gap_2()
                                        .child(field("分组", &self.book.group, 5).flex_1())
                                        .child(field("标签", &self.book.tags, 6).flex_1()),
                                ),
                        )
                    })
                    .when_some(self.error, |col, e| col.child(theme::alert(e))),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .p_4()
                    .bg(rgb(theme::p().surface))
                    .border_t_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(quick, |foot| {
                        foot.child(
                            Button::new("save-as-host")
                                .small()
                                .w_full()
                                .label("完善信息并保存为常用主机")
                                .on_click(cx.listener(|ui, _, _, cx| {
                                    ui.drawer = Some(Drawer::EditHost);
                                    cx.notify();
                                })),
                        )
                    })
                    .when(!quick, |foot| foot.child(self.host_actions(cx)))
                    .child(
                        Button::new("connect")
                            .debug_selector(|| format!("connect-{}", self.tabs.len()))
                            .primary()
                            .w_full()
                            .label("核对指纹并连接")
                            .on_click(cx.listener(Self::connect)),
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
