#![windows_subsystem = "windows"]

mod hosts;
mod library;
mod terminal;
#[cfg(test)]
mod ui_tests;
mod vault;

use gpui::{prelude::*, *};
use gpui_component::{
    Root, Theme, ThemeMode,
    button::{Button, ButtonVariants},
    input::{Input, InputState},
};
use protocol::{Failure, Request, Screen, Target, Update};
use std::io;
use tokio::sync::mpsc;

// Keep pipe IO off GPUI's event thread. The UI only sees the newest complete frame.
async fn bridge(
    pid: u32,
    mut requests: mpsc::Receiver<Request>,
    updates: async_channel::Sender<Update>,
) -> io::Result<()> {
    let (mut reader, mut writer) = tokio::io::split(protocol::pipe::connect(pid)?);
    let read = async {
        loop {
            let update = protocol::receive(&mut reader).await?;
            if updates.force_send(update).is_err() {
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
    Identities,
    PinChange(Target, Target),
    Waiting(&'static str),
    Password(Entity<InputState>),
    Terminal(Screen),
    Ending(&'static str),
    Closed(&'static str),
}

struct EasyCatty {
    page: Page,
    book: hosts::Book,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    pin: Entity<InputState>,
    error: Option<&'static str>,
    requests: mpsc::Sender<Request>,
    focus: FocusHandle,
    composition: String,
    last_size: Option<protocol::Size>,
}

impl EasyCatty {
    fn new(pid: u32, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tx, rx) = mpsc::channel(128);
        let (updates, events) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let _ = rt.block_on(bridge(pid, rx, updates));
        });
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(update) = events.recv().await {
                if this
                    .update_in(cx, |ui, window, cx| ui.apply(update, window, cx))
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |ui, cx| {
                ui.disconnected(cx);
            });
        })
        .detach();
        Self::with_requests(tx, library::Library::local(), window, cx)
    }

    fn with_requests(
        tx: mpsc::Sender<Request>,
        db: library::Result<library::Library>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            page: Page::Waiting("正在连接本机会话进程…"),
            host: cx.new(|cx| InputState::new(window, cx).placeholder("主机名或 IP 地址")),
            port: cx.new(|cx| InputState::new(window, cx).default_value("22")),
            user: cx.new(|cx| InputState::new(window, cx).placeholder("登录用户名")),
            pin: cx.new(|cx| InputState::new(window, cx).placeholder("SHA256:…")),
            book: hosts::Book::new(db, window, cx),
            requests: tx,
            error: None,
            focus: cx.focus_handle(),
            composition: String::new(),
            last_size: None,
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
        self.page = Page::Closed(reason);
        cx.notify();
    }

    fn apply(&mut self, update: Update, window: &mut Window, cx: &mut Context<Self>) {
        // A final in-flight frame must not reactivate input after the user chose End.
        if matches!(self.page, Page::Ending(_) | Page::Closed(_)) {
            return;
        }
        self.page = match update {
            Update::Form(failure) => {
                self.book.remember = false;
                self.book.pending = None;
                self.error = failure.map(|f| match f {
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
                self.host.update(cx, |s, cx| s.focus(window, cx));
                Page::Form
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
            Update::Frame(screen) => {
                if !matches!(self.page, Page::Terminal(_)) {
                    if !screen.demo {
                        self.logged_in(cx);
                    }
                    self.focus.focus(window);
                }
                Page::Terminal(screen)
            }
        };
        cx.notify();
    }

    fn submit(&mut self, request: Request, status: &'static str, cx: &mut Context<Self>) {
        let ending = matches!(request, Request::End);
        if self.requests.try_send(request).is_ok() {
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
        self.submit(Request::Connect(target), "正在核对服务器身份…", cx);
    }

    fn login(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.error = self.authenticate(false, cx).err();
        cx.notify();
    }
}

fn field(label: &'static str, state: &Entity<InputState>, index: isize) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .text_sm()
        .text_color(rgb(0xbcc9da))
        .child(label)
        .child(Input::new(state).tab_index(index))
}

impl Render for EasyCatty {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if matches!(self.page, Page::Terminal(_)) {
            return self.terminal(window, cx).into_any_element();
        }
        let mut panel = div()
            .id("connection-form")
            .w(px(494.))
            .max_h(window.viewport_size().height - px(24.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .p_5()
            .rounded_xl()
            .border_1()
            .border_color(rgb(0x283747))
            .bg(rgb(0x14202e))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_color(rgb(0x5ee6be))
                            .font_family("Consolas")
                            .text_xl()
                            .child(">_"),
                    )
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("EasyCatty"),
                    ),
            );
        match &self.page {
            Page::Form => {
                panel = panel
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("快速连接"),
                    )
                    .child(field("主机名称", &self.book.name, 4))
                    .child(
                        div()
                            .flex()
                            .gap_3()
                            .child(field("主机地址", &self.host, 0).flex_1())
                            .child(field("端口", &self.port, 1).w(px(92.))),
                    )
                    .child(field("用户名", &self.user, 2))
                    .child(self.identity_button(cx))
                    .child(field("可信主机指纹", &self.pin, 3))
                    .child(
                        div()
                            .flex()
                            .gap_3()
                            .child(field("分组", &self.book.group, 5).flex_1())
                            .child(field("标签", &self.book.tags, 6).flex_1()),
                    )
                    .child(self.host_actions(cx))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x99adc3))
                            .child("请向管理员独立核实指纹。验证通过后才允许使用凭据。"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(Button::new("demo").label("离线演示").on_click(cx.listener(
                                |ui, _, _, cx| {
                                    ui.submit(Request::Demo, "正在打开离线演示…", cx);
                                },
                            )))
                            .child(
                                Button::new("connect")
                                    .primary()
                                    .label("核对指纹并连接")
                                    .on_click(cx.listener(Self::connect)),
                            ),
                    );
            }
            Page::Identities => panel = panel.child(self.identity_panel(cx)),
            Page::PinChange(old, new) => panel = panel.child(self.pin_panel(old, new, cx)),
            Page::Password(password) => {
                panel = panel
                    .child(div().text_color(rgb(0x5ee6be)).child("主机指纹已核实"))
                    .child(format!(
                        "{} @ {} : {}",
                        self.user.read(cx).value(),
                        self.host.read(cx).value(),
                        self.port.read(cx).value()
                    ))
                    .child(field(self.book.secret_label(), password, 0))
                    .child(self.credential_actions(cx))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .child(Button::new("cancel").label("返回").on_click(cx.listener(
                                |ui, _, _, cx| {
                                    ui.submit(Request::Cancel, "正在取消…", cx);
                                },
                            )))
                            .child(
                                Button::new("login")
                                    .primary()
                                    .label("登录")
                                    .on_click(cx.listener(Self::login)),
                            ),
                    );
            }
            Page::Waiting(label) | Page::Ending(label) => panel = panel.child(*label),
            Page::Closed(reason) => {
                panel = panel.child(*reason).child(
                    Button::new("close")
                        .label("关闭窗口")
                        .on_click(|_, window, _| window.remove_window()),
                )
            }
            Page::Terminal(_) => unreachable!(),
        }
        if let Some(error) = self.error {
            panel = panel.child(div().text_sm().text_color(rgb(0xffa692)).child(error));
        }
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x0b121d))
            .text_color(rgb(0xe7eff8))
            .when(matches!(self.page, Page::Form), |root| {
                root.child(self.sidebar(cx))
            })
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(panel),
            )
            .into_any_element()
    }
}

fn init(cx: &mut App) {
    gpui_component::init(cx);
    // Terminal Tab must take precedence over the form's focus navigation.
    cx.bind_keys([KeyBinding::new(
        "tab",
        terminal::SendTab,
        Some("EasyCattyTerminal"),
    )]);
}

fn main() {
    let Some(pid) = std::env::args().nth(1).and_then(|s| s.parse::<u32>().ok()) else {
        // Double-clicking desktop.exe starts the host, which launches its own UI child.
        if let Ok(path) = std::env::current_exe() {
            let _ = std::process::Command::new(path.with_file_name("session-host.exe")).spawn();
        }
        return;
    };
    if protocol::pipe::verify_host_image(pid).is_err() {
        std::process::exit(2);
    }
    Application::new().run(move |cx| {
        init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1060.), px(740.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(850.), px(560.))),
            titlebar: Some(TitlebarOptions {
                title: Some("EasyCatty".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        cx.open_window(options, move |window, cx| {
            let view = cx.new(|cx| EasyCatty::new(pid, window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        })
        .expect("Cannot open EasyCatty window");
        cx.activate(true);
    });
}
