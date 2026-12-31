use super::*;
use gpui_component::input::InputEvent;
use library::{Filter, Host, Identity, Library};
#[path = "identity.rs"]
mod identity;
#[path = "maintenance.rs"]
mod maintenance;

pub(super) struct Book {
    db: library::Result<Library>,
    rows: Vec<Host>,
    selected: i64,
    pub name: Entity<InputState>,
    pub group: Entity<InputState>,
    pub tags: Entity<InputState>,
    search: Entity<InputState>,
    picked: Option<i64>,
    filter: Filter,
    pub group_filter: Option<String>,
    pub compact: bool,
    scroll: UniformListScrollHandle,
    favorite: bool,
    deleting: bool,
    advanced: bool,
    form_focus: FocusHandle,
    pub quick: bool,
    identities: Vec<Identity>,
    identity: Option<i64>,
    identity_name: Entity<InputState>,
    identity_user: Entity<InputState>,
    key_path: Entity<InputState>,
    removing: Option<i64>,
    adding_identity: bool,
    pub secret: Option<Entity<InputState>>,
    pub remember: bool,
    pub pending: Option<Vec<u8>>,
    pub auto_target: Option<i64>,
    pub auto_jump: Option<i64>,
    pub jump_host: Option<i64>,
    pub snippets: Vec<library::Snippet>,
    pub editing_snippet: i64,
    pub snippet_name: Entity<InputState>,
    pub snippet_category: Entity<InputState>,
    pub snippet_command: Entity<InputState>,
    pub import_entries: Vec<ssh_config::ImportedHost>,
    pub import_source: Option<String>,
    pub import_notice: Option<String>,
    pub tunnel_rules: Vec<library::SavedTunnel>,
    pub editing_tunnel: i64,
    pub tunnel_mode: protocol::tunnels::Mode,
    pub tunnel_session: Option<SessionId>,
    pub tunnel_name: Entity<InputState>,
    pub tunnel_bind_host: Entity<InputState>,
    pub tunnel_bind_port: Entity<InputState>,
    pub tunnel_target_host: Entity<InputState>,
    pub tunnel_target_port: Entity<InputState>,
}

impl Book {
    pub fn new(
        db: library::Result<Library>,
        window: &mut Window,
        cx: &mut Context<EasyCatty>,
    ) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索主机或输入 ssh user@host"));
        cx.subscribe_in(
            &search,
            window,
            |ui, _, event: &InputEvent, w, cx| match event {
                InputEvent::Change => {
                    ui.book.picked = None;
                    ui.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => ui.open_search_result(w, cx),
                _ => {}
            },
        )
        .detach();
        let mut book = Self {
            db: Err("主机库未打开。"),
            rows: vec![],
            selected: 0,
            name: cx.new(|cx| InputState::new(window, cx).placeholder("默认使用主机地址")),
            group: cx.new(|cx| InputState::new(window, cx).placeholder("可选分组")),
            tags: cx.new(|cx| InputState::new(window, cx).placeholder("空格分隔")),
            search,
            picked: None,
            filter: Filter::All,
            group_filter: None,
            compact: false,
            scroll: UniformListScrollHandle::new(),
            favorite: false,
            deleting: false,
            advanced: false,
            form_focus: cx.focus_handle(),
            quick: false,
            identities: Vec::new(),
            identity: None,
            removing: None,
            adding_identity: false,
            secret: None,
            remember: false,
            pending: None,
            auto_target: None,
            auto_jump: None,
            jump_host: None,
            identity_name: cx.new(|cx| InputState::new(window, cx).placeholder("例如：测试环境")),
            identity_user: cx.new(|cx| InputState::new(window, cx).placeholder("登录用户名")),
            key_path: cx.new(|cx| {
                InputState::new(window, cx).placeholder("留空使用密码；否则填写本机加密私钥路径")
            }),
            snippets: Vec::new(),
            editing_snippet: 0,
            snippet_name: cx
                .new(|cx| InputState::new(window, cx).placeholder("例如：查看监听端口")),
            snippet_category: cx
                .new(|cx| InputState::new(window, cx).placeholder("例如：网络 / 日志")),
            snippet_command: cx.new(|cx| {
                InputState::new(window, cx)
                    .multi_line(true)
                    .rows(4)
                    .placeholder("输入单行或多行命令")
            }),
            import_entries: Vec::new(),
            import_source: None,
            import_notice: None,
            tunnel_rules: Vec::new(),
            editing_tunnel: 0,
            tunnel_mode: protocol::tunnels::Mode::Local,
            tunnel_session: None,
            tunnel_name: cx
                .new(|cx| InputState::new(window, cx).placeholder("例如：本地映射数据库")),
            tunnel_bind_host: cx.new(|cx| InputState::new(window, cx).default_value("127.0.0.1")),
            tunnel_bind_port: cx.new(|cx| InputState::new(window, cx).placeholder("18080")),
            tunnel_target_host: cx.new(|cx| InputState::new(window, cx).default_value("127.0.0.1")),
            tunnel_target_port: cx.new(|cx| InputState::new(window, cx).placeholder("8080")),
        };
        book.load(db);
        book
    }

    pub fn secret_input(
        &mut self,
        w: &mut Window,
        cx: &mut Context<EasyCatty>,
    ) -> Entity<InputState> {
        self.secret
            .get_or_insert_with(|| {
                cx.new(|cx| {
                    InputState::new(w, cx)
                        .masked(true)
                        .placeholder("留空使用已记凭据，否则连接时输入")
                })
            })
            .clone()
    }

    pub fn reset_secret(&mut self) {
        self.secret = None;
        self.remember = false;
        self.pending = None;
        self.auto_target = None;
        self.auto_jump = None;
        self.adding_identity = false;
    }

    pub fn load(&mut self, db: library::Result<Library>) {
        self.db = db;
        if let Err(e) = self.refresh() {
            self.rows.clear();
            self.identities.clear();
            self.snippets.clear();
            self.tunnel_rules.clear();
            self.db = Err(e);
        }
    }

    pub fn library(&self) -> library::Result<&Library> {
        self.db.as_ref().map_err(|e| *e)
    }

    pub fn refresh(&mut self) -> library::Result<()> {
        self.rows = self.library()?.hosts()?;
        self.identities = self.library()?.identities()?;
        self.snippets = self.library()?.snippets()?;
        self.tunnel_rules = self.library()?.tunnel_rules()?;
        Ok(())
    }

    pub fn jump_target(&self) -> Option<Target> {
        let id = self.jump_host?;
        self.rows
            .iter()
            .find(|h| h.id == id)
            .map(|h| h.target.clone())
    }

    pub fn selected_jump(&self, target: &Target) -> Option<&Host> {
        self.rows
            .iter()
            .find(|h| Some(h.id) == self.jump_host && h.target == *target)
    }

    pub fn identity_by_id(&self, id: Option<i64>) -> Option<&Identity> {
        let id = id?;
        self.identities.iter().find(|i| i.id == id)
    }

    pub fn hosts_slice(&self) -> &[Host] {
        &self.rows
    }

    pub fn snippet_count(&self) -> usize {
        self.snippets.len()
    }

    fn selected(&self) -> Option<&Host> {
        self.rows.iter().find(|h| h.id == self.selected)
    }

    pub fn is_saved(&self) -> bool {
        self.selected != 0
    }

    pub fn selected_name(&self) -> Option<&str> {
        self.selected().map(|h| h.name.as_str())
    }

    pub fn host_count(&self) -> usize {
        self.rows.len()
    }

    pub fn favorite_count(&self) -> usize {
        self.rows.iter().filter(|h| h.favorite).count()
    }

    pub fn identity_count(&self) -> usize {
        self.identities.len()
    }

    fn matching(&self, cx: &App) -> Vec<usize> {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut indexes: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                (self.group_filter.as_ref().is_none_or(|g| &h.group == g)
                    && h.matches(&query, self.filter))
                .then_some(i)
            })
            .collect();
        if self.filter == Filter::Recent {
            indexes.sort_by_key(|&i| std::cmp::Reverse(self.rows[i].recent));
        }
        indexes
    }

    pub fn profile_for(&self, c: &protocol::Connection) -> Option<&Host> {
        let id = c.profile?;
        let h = self
            .rows
            .iter()
            .find(|h| h.id == id && h.target == c.target && h.identity == c.identity)?;
        match (h.jump_host, &c.jump) {
            (None, None) => Some(h),
            (Some(j), Some(jump))
                if self
                    .rows
                    .iter()
                    .any(|other| other.id == j && &other.target == jump) =>
            {
                Some(h)
            }
            _ => None,
        }
    }

    pub fn groups(&self) -> Vec<(String, usize)> {
        let mut counts = std::collections::BTreeMap::<String, usize>::new();
        let mut ungrouped = 0usize;
        for h in &self.rows {
            if h.group.is_empty() {
                ungrouped += 1;
            } else {
                *counts.entry(h.group.clone()).or_default() += 1;
            }
        }
        let mut list: Vec<_> = counts.into_iter().collect();
        if !list.is_empty() && ungrouped > 0 {
            list.push((String::new(), ungrouped));
        }
        list
    }
}

impl EasyCatty {
    pub fn target(&self, cx: &App) -> Target {
        let mut t = Target {
            host: self.host.read(cx).value().trim().to_owned(),
            port: self.port.read(cx).value().trim().parse().unwrap_or(0),
            user: self.user.read(cx).value().trim().to_owned(),
            pin: self.pin.read(cx).value().trim().to_owned(),
        };
        if t.pin.is_empty() {
            if let Some(approved) = &self.temporary_trust
                && approved.host == t.host
                && approved.port == t.port
                && approved.user == t.user
            {
                return approved.clone();
            }
            if let Some(h) = self.book.rows.iter().find(|h| {
                !h.target.pin.is_empty()
                    && h.target.port == t.port
                    && h.target.host.eq_ignore_ascii_case(&t.host)
            }) {
                t.pin.clone_from(&h.target.pin);
            }
        }
        t
    }

    pub fn connection(&self, target: Target) -> protocol::Connection {
        let profile = self
            .book
            .selected()
            .filter(|h| h.target == target && h.identity == self.book.identity)
            .map(|h| h.id);
        protocol::Connection {
            target,
            identity: self.book.identity,
            profile,
            jump: self.book.jump_target(),
        }
    }

    pub fn restore_target(
        &mut self,
        c: &protocol::Connection,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.book.profile_for(c).map_or(0, |h| h.id);
        self.select_host(id, w, cx);
        if id == 0 {
            let t = &c.target;
            self.book.identity = c.identity;
            for (field, value) in [
                (&self.host, t.host.clone()),
                (&self.port, t.port.to_string()),
                (&self.user, t.user.clone()),
                (&self.pin, t.pin.clone()),
            ] {
                field.update(cx, |s, cx| s.set_value(value, w, cx));
            }
        }
        self.book.quick = id == 0;
    }

    pub fn identity_name(&self, id: Option<i64>) -> &str {
        match id {
            Some(id) => self
                .book
                .identities
                .iter()
                .find(|i| i.id == id)
                .map(|i| i.name.as_str())
                .unwrap_or("身份已移除"),
            None => "手动密码",
        }
    }

    pub fn jump_host_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let candidates: Vec<i64> = self
            .book
            .rows
            .iter()
            .filter(|h| h.id != self.book.selected)
            .map(|h| h.id)
            .collect();
        let current = self
            .book
            .jump_host
            .and_then(|id| self.book.rows.iter().find(|h| h.id == id));
        let (label, color) = match current {
            Some(h) => (
                format!("经跳板 · {} ({})", h.name, h.target.host),
                theme::p().text,
            ),
            None => ("直连（点击选择跳板机）".to_owned(), theme::p().text_muted),
        };
        div()
            .id("cycle-jump-host")
            .h(px(34.))
            .px_3()
            .rounded_lg()
            .bg(rgb(theme::p().input_bg))
            .border_1()
            .border_color(rgb(theme::p().border))
            .hover(|s| s.bg(rgb(theme::p().elevated)))
            .cursor_pointer()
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
                    .child(icons::icon(
                        "plug",
                        14.,
                        if current.is_some() {
                            theme::p().accent_text
                        } else {
                            theme::p().text_muted
                        },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(rgb(color))
                            .child(label),
                    ),
            )
            .child(icons::icon("chevron-right", 14., theme::p().text_dim))
            .on_click(cx.listener(move |ui, _, _, cx| {
                if candidates.is_empty() {
                    ui.book.jump_host = None;
                } else {
                    ui.book.jump_host = match ui.book.jump_host {
                        None => Some(candidates[0]),
                        Some(cur) => candidates
                            .iter()
                            .position(|&id| id == cur)
                            .and_then(|pos| candidates.get(pos + 1).copied()),
                    };
                }
                cx.notify();
            }))
    }

    pub fn select_host(&mut self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        self.temporary_trust = None;
        self.book.reset_secret();
        self.book.selected = id;
        self.book.picked = None;
        self.book.quick = false;
        self.book.deleting = false;
        self.error = None;
        self.book.favorite = self.book.selected().is_some_and(|h| h.favorite);
        self.book.identity = self.book.selected().and_then(|h| h.identity);
        self.book.jump_host = self.book.selected().and_then(|h| h.jump_host);
        self.book.advanced = self.book.jump_host.is_some();
        let h = self.book.selected();
        let port = h.map(|h| h.target.port).unwrap_or(22).to_string();
        for (field, value) in [
            (&self.host, h.map_or("", |h| h.target.host.as_str())),
            (&self.port, port.as_str()),
            (&self.user, h.map_or("", |h| h.target.user.as_str())),
            (&self.pin, ""),
            (&self.book.name, h.map_or("", |h| h.name.as_str())),
            (&self.book.group, h.map_or("", |h| h.group.as_str())),
            (&self.book.tags, h.map_or("", |h| h.tags.as_str())),
        ] {
            field.update(cx, |s, cx| s.set_value(value.to_owned(), w, cx));
        }
        self.host.update(cx, |s, cx| s.focus(w, cx));
        cx.notify();
    }

    pub fn save_host(&mut self, quick: bool, cx: &mut Context<Self>) -> library::Result<()> {
        let target = self.target(cx);
        target.validate_profile()?;
        let name = self.book.name.read(cx).value();
        let h = Host {
            id: if quick { 0 } else { self.book.selected },
            name: if name.trim().is_empty() {
                target.host.clone()
            } else {
                name.trim().to_owned()
            },
            target,
            group: self.book.group.read(cx).value().trim().to_owned(),
            tags: self.book.tags.read(cx).value().trim().to_owned(),
            favorite: quick || self.book.favorite,
            recent: 0,
            identity: self.book.identity,
            remembered: false,
            jump_host: self.book.jump_host,
        };
        let db = self.book.library()?;
        let id = db.save(&h, quick)?;
        self.book.selected = id;
        self.book.picked = None;
        self.book.quick = false;
        self.book.deleting = false;
        self.book.refresh()?;
        cx.notify();
        Ok(())
    }

    pub fn logged_in(&mut self, cx: &App) {
        let t = self.target(cx);
        // A reattached window has no form data; never save an empty host.
        if t.validate().is_err() {
            return;
        }
        let pending = self.book.pending.take();
        if let Some(h) = self
            .book
            .selected()
            .filter(|h| h.target == t && h.identity == self.book.identity)
        {
            self.error = self
                .book
                .library()
                .and_then(|db| {
                    db.used(h.id)?;
                    if let Some(bytes) = pending {
                        db.store_secret(h, Some(&bytes))?;
                    }
                    Ok(())
                })
                .err();
            if self.error.is_none() {
                self.error = self.book.refresh().err();
            }
        } else {
            self.book.quick = true;
        }
    }

    pub fn connection_panel(
        &self,
        mode: Drawer,
        secret: &Entity<InputState>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = theme::p();
        let quick = mode == Drawer::QuickConnect;
        let remembered = !quick && self.saved_target(cx).is_some_and(|h| h.remembered);
        let book = &self.book;
        let heading = if quick {
            "快速连接".to_string()
        } else if let Some(name) = book.selected_name() {
            format!("编辑主机 · {name}")
        } else {
            "新建主机".to_string()
        };
        let label = |text: &'static str| {
            div()
                .text_size(px(13.))
                .text_color(rgb(p.text_muted))
                .child(text)
        };
        let field = |name: &'static str, state: &Entity<InputState>, index: isize| {
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .min_w_0()
                .flex_shrink_0()
                .debug_selector(|| name.into())
                .child(label(name))
                .child(Styled::h(Input::new(state).tab_index(index), px(36.)))
        };
        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .px_6()
            .h(px(64.))
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(p.border_subtle))
            .child(icons::icon(
                if quick { "bolt" } else { "server" },
                19.,
                p.accent_text,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(heading),
            )
            .when(!quick, |row| {
                row.child(
                    Button::new("star")
                        .ghost()
                        .icon(icons::glyph(if book.favorite {
                            "star-fill"
                        } else {
                            "star"
                        }))
                        .text_color(rgb(if book.favorite { p.warn } else { p.text_muted }))
                        .tooltip(if book.favorite {
                            "取消收藏"
                        } else {
                            "收藏主机"
                        })
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.book.favorite = !ui.book.favorite;
                            cx.notify();
                        })),
                )
            })
            .child(
                Button::new("close-drawer")
                    .ghost()
                    .icon(icons::glyph("win-close"))
                    .tooltip("关闭")
                    .on_click(cx.listener(|ui, _, _, cx| ui.close_drawer(cx))),
            );
        let body = div()
            .id("connection-form")
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .px_6()
                    .py_5()
                    .child(
                        div()
                            .flex()
                            .gap_4()
                            .child(field("主机地址", &self.host, 0).flex_1())
                            .child(field("端口", &self.port, 1).w(px(112.))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_4()
                            .child(field("用户名", &self.user, 2).flex_1())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1p5()
                                    .debug_selector(|| "host-secret".into())
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(label(book.secret_label()))
                                            .when(cfg!(windows) && !quick, |d| {
                                                d.child(self.remember_checkbox(cx))
                                            }),
                                    )
                                    .child(Styled::h(
                                        Input::new(secret).tab_index(3).mask_toggle(),
                                        px(36.),
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_4()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1p5()
                                    .child(label("认证方式"))
                                    .child(self.identity_button(cx)),
                            )
                            .when(!quick, |d| {
                                d.child(field("主机名称（可选）", &book.name, 4).flex_1())
                            }),
                    )
                    .child(
                        div()
                            .id("advanced")
                            .debug_selector(|| "advanced".into())
                            .flex()
                            .items_center()
                            .gap_2()
                            .border_t_1()
                            .border_color(rgb(p.border_subtle))
                            .pt_3()
                            .cursor_pointer()
                            .child(icons::icon(
                                if book.advanced {
                                    "chevron-down"
                                } else {
                                    "chevron-right"
                                },
                                15.,
                                p.text_muted,
                            ))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("更多选项"),
                            )
                            .child(label(if quick {
                                if book.host_count() > 0 {
                                    "指纹、跳板机"
                                } else {
                                    "指定可信指纹"
                                }
                            } else if book.host_count() > usize::from(book.is_saved()) {
                                "分组、标签、指纹与跳板机"
                            } else {
                                "分组、标签与指纹"
                            }))
                            .on_click(cx.listener(|ui, _, w, cx| {
                                ui.book.form_focus.focus(w);
                                ui.book.advanced = !ui.book.advanced;
                                cx.notify();
                            })),
                    )
                    .when(book.advanced, |d| {
                        d.child(field("指定可信指纹（可选）", &self.pin, 7))
                            .when_some(
                                book.selected().filter(|h| !h.target.pin.is_empty()),
                                |d, h| {
                                    d.child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(rgb(p.text_muted))
                                            .child(format!("已保存：{}", h.target.pin)),
                                    )
                                },
                            )
                            .when(!quick, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .gap_4()
                                        .child(field("分组", &book.group, 8).flex_1())
                                        .child(field("标签", &book.tags, 9).flex_1()),
                                )
                            })
                            .when(book.host_count() > usize::from(book.is_saved()), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_1p5()
                                        .child(label("跳板机"))
                                        .child(self.jump_host_button(cx)),
                                )
                            })
                    }),
            );
        let footer = div()
            .flex_shrink_0()
            .px_6()
            .py_4()
            .flex()
            .flex_col()
            .gap_3()
            .border_t_1()
            .border_color(rgb(p.border_subtle))
            .when(remembered, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .text_color(rgb(p.text_muted))
                        .child(icons::icon("shield", 14., p.success_text))
                        .child("已记住凭据，留空自动登录。")
                        .child(self.forget_button(cx)),
                )
            })
            .when_some(self.error.filter(|_| !book.adding_identity), |d, e| {
                d.child(theme::alert(e))
            })
            .child(self.host_actions(quick, cx));
        let panel = theme::card_chrome(604.)
            .debug_selector(|| "host-dialog".into())
            .p_0()
            .gap_0()
            .max_h(window.viewport_size().height - px(52.))
            .overflow_hidden()
            .child(header)
            .child(body)
            .child(footer);
        theme::scrim()
            .track_focus(&book.form_focus)
            .on_action(cx.listener(|ui, _: &gpui_component::input::Enter, _, cx| {
                cx.stop_propagation();
                if !ui.book.deleting && !ui.book.adding_identity && ui.closing.is_none() {
                    ui.connect(cx);
                }
            }))
            .on_action(
                cx.listener(|ui, _: &gpui_component::input::Escape, _, cx| ui.dismiss_form(cx)),
            )
            .on_key_down(cx.listener(|ui, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    ui.dismiss_form(cx);
                }
            }))
            .child(panel)
            .when(book.adding_identity, |d| {
                d.child(self.new_identity_overlay(cx))
            })
    }

    fn dismiss_form(&mut self, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.book.adding_identity {
            self.book.adding_identity = false;
            self.error = None;
            cx.notify();
        } else if self.book.deleting {
            self.book.deleting = false;
            cx.notify();
        } else {
            self.close_drawer(cx);
        }
    }

    fn host_actions(&self, quick: bool, cx: &mut Context<Self>) -> Div {
        let actions = div().flex().items_center().gap_2().justify_end();
        if self.book.deleting {
            return actions
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::p().danger))
                        .child("确认删除？"),
                )
                .child(
                    Button::new("delete-yes")
                        .small()
                        .danger()
                        .label("确认删除")
                        .on_click(cx.listener(|ui, _, w, cx| {
                            let result = ui
                                .book
                                .library()
                                .and_then(|db| db.remove(ui.book.selected))
                                .and_then(|_| ui.book.refresh());
                            if let Err(e) = result {
                                ui.error = Some(e);
                            } else {
                                ui.select_host(0, w, cx);
                                ui.drawer = None;
                            }
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("delete-cancel")
                        .small()
                        .label("取消")
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.book.deleting = false;
                            cx.notify();
                        })),
                );
        }
        actions
            .when(quick, |d| {
                d.child(
                    Button::new("save-as-host")
                        .ghost()
                        .compact()
                        .label("转为新建主机")
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.drawer = Some(Drawer::EditHost);
                            cx.notify();
                        })),
                )
            })
            .when(!quick && self.book.is_saved(), |d| {
                d.child(
                    Button::new("delete")
                        .ghost()
                        .compact()
                        .text_color(rgb(theme::p().danger))
                        .label("删除主机")
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.book.deleting = true;
                            cx.notify();
                        })),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("cancel-host")
                    .ghost()
                    .label("取消")
                    .h(px(36.))
                    .on_click(cx.listener(|ui, _, _, cx| ui.close_drawer(cx))),
            )
            .when(!quick, |d| {
                d.child(
                    Button::new("save")
                        .h(px(36.))
                        .tooltip("只保存主机配置，不保存密码或私钥口令")
                        .label(if self.book.is_saved() {
                            "保存修改"
                        } else {
                            "仅保存配置"
                        })
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.error = ui.save_host(false, cx).err();
                            if ui.error.is_none() {
                                ui.close_drawer(cx);
                            }
                            cx.notify();
                        })),
                )
            })
            .child(
                Button::new("connect")
                    .debug_selector(|| format!("connect-{}", self.tabs.len()))
                    .primary()
                    .h(px(36.))
                    .label(if quick { "连接" } else { "保存并连接" })
                    .on_click(cx.listener(|ui, _, _, cx| ui.connect(cx))),
            )
    }

    pub fn toggle_host_layout(&mut self, cx: &mut Context<Self>) {
        self.book.compact = !self.book.compact;
        self.book.picked = None;
        self.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.save_preferences(cx);
    }

    fn show_hosts(&mut self, filter: Filter, group: Option<String>, cx: &mut Context<Self>) {
        self.page = Page::Form;
        self.drawer = None;
        self.error = None;
        self.book.filter = filter;
        self.book.group_filter = group;
        self.book.picked = None;
        self.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    pub fn nav_rail(&self, cx: &mut Context<Self>) -> Div {
        let p = theme::p();
        let book = &self.book;
        let on_hosts = matches!(self.page, Page::Form);
        let label = |s: &'static str| div().px_3().pt_3().pb_1().child(theme::section_label(s));
        let mut rail = div()
            .w(px(208.))
            .h_full()
            .flex_shrink_0()
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .bg(rgb(p.sidebar))
            .border_r_1()
            .border_color(rgb(p.border_subtle))
            .child(label("主机"));
        for (id, icon, name, filter, count) in [
            ("all", "server", "全部主机", Filter::All, book.host_count()),
            (
                "starred",
                "star",
                "收藏",
                Filter::Favorites,
                book.favorite_count(),
            ),
            (
                "recent",
                "clock",
                "最近使用",
                Filter::Recent,
                book.rows.iter().filter(|h| h.recent > 0).count(),
            ),
        ] {
            let active = on_hosts && book.group_filter.is_none() && book.filter == filter;
            rail = rail.child(
                theme::nav_item(id, icon, name, active)
                    .when(count > 0, |d| {
                        d.child(div().text_size(px(12.)).child(count.to_string()))
                    })
                    .on_click(cx.listener(move |ui, _, _, cx| ui.show_hosts(filter, None, cx))),
            );
        }
        rail.child(
            div()
                .border_t_1()
                .border_color(rgb(p.border_subtle))
                .child(label("工具")),
        )
        .child(
            theme::nav_item(
                "identities",
                "key",
                "身份与密钥",
                matches!(self.page, Page::Identities),
            )
            .when(book.identity_count() > 0, |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .child(book.identity_count().to_string()),
                )
            })
            .on_click(cx.listener(|ui, _, w, cx| {
                ui.error = ui.book.refresh().err();
                if ui.error.is_none() {
                    let user = ui.user.read(cx).value();
                    ui.book
                        .identity_user
                        .update(cx, |s, cx| s.set_value(user, w, cx));
                    ui.book.removing = None;
                    ui.page = Page::Identities;
                }
                cx.notify();
            })),
        )
        .child(
            theme::nav_item(
                "snippets",
                "code",
                "命令片段",
                matches!(self.page, Page::Snippets),
            )
            .when(book.snippet_count() > 0, |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .child(book.snippet_count().to_string()),
                )
            })
            .on_click(cx.listener(|ui, _, _, cx| ui.open_snippets(cx))),
        )
        .child(
            theme::nav_item(
                "tunnels",
                "plug",
                "端口转发",
                matches!(self.page, Page::Tunnels),
            )
            .when(book.tunnel_rules.len() > 0, |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .child(book.tunnel_rules.len().to_string()),
                )
            })
            .on_click(cx.listener(|ui, _, _, cx| ui.open_tunnels(cx))),
        )
        .child(div().flex_1())
        .child(
            theme::nav_item(
                "import",
                "import",
                "导入 SSH 配置",
                matches!(self.page, Page::ImportSsh),
            )
            .on_click(cx.listener(|ui, _, _, cx| ui.open_ssh_import(cx))),
        )
    }

    fn host_sessions(&self, id: i64) -> Vec<SessionId> {
        self.tabs
            .iter()
            .filter(|t| {
                t.online
                    && t.connection
                        .as_ref()
                        .filter(|c| c.profile == Some(id))
                        .and_then(|c| self.book.profile_for(c))
                        .is_some_and(|h| h.id == id)
            })
            .map(|t| t.id)
            .collect()
    }

    pub fn activate_host(&mut self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .book
            .rows
            .iter()
            .find(|h| h.id == id)
            .is_some_and(|h| h.identity.is_some() && self.book.identity_by_id(h.identity).is_none())
        {
            self.open_edit_host(id, w, cx);
            return;
        }
        match self.host_sessions(id).as_slice() {
            [] => self.connect_saved_host(id, w, cx),
            [sid] => self.switch(*sid, cx),
            _ => self.open_sessions(tabs::Picker::Host(id), w, cx),
        }
    }

    fn open_search_result(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let raw = self.book.search.read(cx).value();
        let indexes = self.book.matching(cx);
        if let Some(id) = self
            .book
            .picked
            .filter(|&id| indexes.iter().any(|&i| self.book.rows[i].id == id))
        {
            self.activate_host(id, w, cx);
        } else if let Some(q) = ssh_config::parse_quick_ssh(&raw) {
            self.open_quick_prefill(q, w, cx);
        } else if raw.trim().is_empty() {
            self.open_quick_connect(w, cx);
        } else if let [index] = indexes.as_slice() {
            self.activate_host(self.book.rows[*index].id, w, cx);
        } else if indexes.is_empty() && !raw.trim().contains(char::is_whitespace) {
            if let Some(q) = ssh_config::parse_quick_ssh(&format!("ssh {}", raw.trim())) {
                self.open_quick_prefill(q, w, cx);
            }
        } else {
            self.book.search.update(cx, |s, cx| s.focus(w, cx));
        }
    }

    pub fn host_hub(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = theme::p();
        let book = &self.book;
        let indexes = book.matching(cx);
        let raw = book.search.read(cx).value();
        let quick = ssh_config::parse_quick_ssh(raw.as_ref());
        let heading = match book.group_filter.as_deref() {
            Some("") => "未分组",
            Some(g) => g,
            None => match book.filter {
                Filter::All => "全部主机",
                Filter::Favorites => "收藏",
                Filter::Recent => "最近使用",
            },
        };
        let width = f32::from(window.viewport_size().width) - 208.;
        let wide = width >= 760.;
        let list = book.compact;
        let cols = if list {
            1
        } else {
            ((width - 36.) / 232.).floor().clamp(1., 5.) as usize
        };
        let search = div()
            .flex_1()
            .min_w_0()
            .debug_selector(|| "host-search".into())
            .capture_key_down(cx.listener(move |ui, e: &KeyDownEvent, w, cx| {
                match e.keystroke.key.as_str() {
                    "up" | "down" => {
                        let ids: Vec<_> = ui
                            .book
                            .matching(cx)
                            .iter()
                            .map(|&i| ui.book.rows[i].id)
                            .collect();
                        if let Some(index) =
                            tabs::search_index(&ids, ui.book.picked, e.keystroke.key == "down")
                        {
                            ui.book.picked = Some(ids[index]);
                            ui.book
                                .scroll
                                .scroll_to_item(index / cols, ScrollStrategy::Center);
                        }
                    }
                    "escape" => {
                        ui.book.picked = None;
                        ui.book.search.update(cx, |s, cx| s.set_value("", w, cx));
                    }
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(Styled::h(
                Input::new(&book.search)
                    .disabled(self.drawer.is_some())
                    .prefix(icons::icon("search", 16., p.text_dim))
                    .cleanable(true),
                px(36.),
            ));
        let mut stage = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(if list { p.canvas } else { p.sidebar }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_5()
                    .h(px(68.))
                    .flex_shrink_0()
                    .bg(rgb(p.surface))
                    .border_b_1()
                    .border_color(rgb(p.border_subtle))
                    .child(search)
                    .child(
                        Button::new("quick")
                            .debug_selector(|| "new-tab".into())
                            .h(px(36.))
                            .label("连接")
                            .tooltip("连接搜索结果或打开快速连接")
                            .on_click(cx.listener(|ui, _, w, cx| ui.open_search_result(w, cx))),
                    )
                    .child(
                        Button::new("view-mode")
                            .ghost()
                            .icon(icons::glyph(if list { "grid" } else { "list" }))
                            .tooltip(if list { "网格视图" } else { "列表视图" })
                            .on_click(cx.listener(|ui, _, _, cx| ui.toggle_host_layout(cx))),
                    )
                    .child(div().h(px(20.)).w(px(1.)).mx_1().bg(rgb(p.border_subtle)))
                    .child(
                        Button::new("add")
                            .debug_selector(|| "add-host".into())
                            .primary()
                            .h(px(36.))
                            .icon(icons::glyph("plus"))
                            .label("新建主机")
                            .on_click(cx.listener(|ui, _, w, cx| ui.open_new_host(w, cx))),
                    )
                    .child(
                        Button::new("local")
                            .h(px(36.))
                            .icon(icons::glyph("terminal"))
                            .label("本地终端")
                            .on_click(cx.listener(|ui, _, _, cx| ui.open_local_terminal(cx))),
                    ),
            )
            .when(self.drawer.is_none(), |d| {
                d.when_some(self.error, |d, e| d.child(theme::alert(e)))
            });
        if raw.is_empty() && book.filter == Filter::All && book.group_filter.is_none() {
            let groups = book.groups();
            if !groups.is_empty() {
                let mut grid = div()
                    .id("group-grid")
                    .max_h(px(140.))
                    .overflow_y_scroll()
                    .px_5()
                    .flex_shrink_0();
                let columns = if list { 3 } else { cols };
                for (r, chunk) in groups.chunks(columns).enumerate() {
                    let mut row = div().flex().gap_3().pb_3();
                    for (i, (name, count)) in chunk.iter().enumerate() {
                        let group = name.clone();
                        row = row.child(
                            div()
                                .id(("group", r * columns + i))
                                .flex_1()
                                .min_w_0()
                                .h(px(58.))
                                .rounded_lg()
                                .bg(rgb(p.surface))
                                .border_1()
                                .border_color(rgb(p.border_subtle))
                                .cursor_pointer()
                                .hover(|d| d.border_color(rgb(p.accent_text)))
                                .flex()
                                .items_center()
                                .gap_3()
                                .px_3()
                                .child(icons::icon("folder", 20., p.accent_text))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(14.))
                                        .child(if name.is_empty() {
                                            "未分组".to_string()
                                        } else {
                                            name.clone()
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(p.text_dim))
                                        .child(count.to_string()),
                                )
                                .on_click(cx.listener(move |ui, _, _, cx| {
                                    ui.show_hosts(Filter::All, Some(group.clone()), cx)
                                })),
                        );
                    }
                    for _ in chunk.len()..columns {
                        row = row.child(div().flex_1().min_w_0());
                    }
                    grid = grid.child(row);
                }
                stage = stage
                    .child(
                        div()
                            .mx_5()
                            .mt_4()
                            .mb_3()
                            .child(theme::section_label("分组")),
                    )
                    .child(grid);
            }
        }
        stage = stage.child(
            div()
                .px_5()
                .h(px(48.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_2()
                .when(book.group_filter.is_some(), |row| {
                    row.child(
                        Button::new("all-groups")
                            .ghost()
                            .compact()
                            .label("全部主机")
                            .on_click(
                                cx.listener(|ui, _, _, cx| ui.show_hosts(Filter::All, None, cx)),
                            ),
                    )
                    .child(icons::icon("chevron-right", 14., p.text_dim))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(heading.to_owned()),
                )
                .when(!indexes.is_empty(), |row| {
                    row.child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(p.text_dim))
                            .child(format!("{} 台主机", indexes.len())),
                    )
                }),
        );
        let previewing = quick.is_some();
        if let Some(q) = quick {
            let preview = format!(
                "{}{}{} : {}",
                q.user,
                if q.user.is_empty() { "" } else { "@" },
                q.host,
                q.port
            );
            stage = stage.child(
                div()
                    .mx_6()
                    .p_3()
                    .rounded_md()
                    .bg(rgba(p.accent_bg))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icons::icon("bolt", 16., p.accent_text))
                    .child(div().flex_1().min_w_0().truncate().child(preview))
                    .child(
                        Button::new("quick-preview")
                            .small()
                            .label("临时连接 ↵")
                            .on_click(cx.listener(|ui, _, w, cx| {
                                let raw = ui.book.search.read(cx).value();
                                if let Some(q) = ssh_config::parse_quick_ssh(raw.as_ref()) {
                                    ui.open_quick_prefill(q, w, cx);
                                }
                            })),
                    ),
            );
        }
        if indexes.is_empty() && previewing {
            return stage;
        }
        if indexes.is_empty() {
            let empty = book.rows.is_empty() && raw.is_empty() && book.filter == Filter::All;
            return stage.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .pb_8()
                    .child(
                        div()
                            .p_3()
                            .rounded_lg()
                            .bg(rgba(p.accent_bg))
                            .child(icons::icon(
                                if empty { "server" } else { "search" },
                                26.,
                                p.accent_text,
                            )),
                    )
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if empty {
                                "还没有保存的主机"
                            } else {
                                "没有匹配的主机"
                            }),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(p.text_muted))
                            .child(if empty {
                                "在上方输入 SSH 地址快速连接，或从本机配置导入。"
                            } else {
                                "尝试更短的关键词，或清除当前筛选。"
                            }),
                    )
                    .when(empty, |d| {
                        d.child(
                            div().pt_2().flex().gap_3().child(
                                Button::new("first-import")
                                    .h(px(34.))
                                    .icon(icons::glyph("import"))
                                    .label("导入 SSH 配置")
                                    .on_click(cx.listener(|ui, _, _, cx| ui.open_ssh_import(cx))),
                            ),
                        )
                    })
                    .when(!empty, |d| {
                        d.child(Button::new("reset").label("清除筛选").on_click(cx.listener(
                            |ui, _, w, cx| {
                                ui.book.search.update(cx, |s, cx| s.set_value("", w, cx));
                                ui.show_hosts(Filter::All, None, cx);
                            },
                        )))
                    }),
            );
        }
        if list {
            stage = stage.child(
                div()
                    .mx_6()
                    .px_3()
                    .h(px(34.))
                    .flex_shrink_0()
                    .rounded_md()
                    .bg(rgb(p.sidebar))
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_xs()
                    .text_color(rgb(p.text_dim))
                    .child(div().flex_1().child("主机 / 目标"))
                    .child(div().w(px(100.)).child("分组"))
                    .when(wide, |d| d.child(div().w(px(124.)).child("认证身份")))
                    .child(div().w(px(166.)).child("会话")),
            );
        }
        stage.child(
            div().flex_1().min_h_0().pb_3().child(
                uniform_list(
                    "hosts",
                    indexes.len().div_ceil(cols),
                    cx.processor(move |ui, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|i| {
                                let mut row = div()
                                    .px_6()
                                    .h(px(if list { 60. } else { 86. }))
                                    .flex()
                                    .gap_3()
                                    .when(!list, |d| d.pb_3());
                                for col in 0..cols {
                                    if let Some(h) = indexes
                                        .get(i * cols + col)
                                        .and_then(|&j| ui.book.rows.get(j))
                                    {
                                        row = row.child(ui.host_item(h, list, wide, cx));
                                    } else {
                                        row = row.child(div().flex_1().min_w_0());
                                    }
                                }
                                row
                            })
                            .collect()
                    }),
                )
                .track_scroll(book.scroll.clone())
                .size_full(),
            ),
        )
    }

    fn host_item(&self, h: &Host, list: bool, wide: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = theme::p();
        let id = h.id;
        let count = self.host_sessions(id).len();
        let missing = h.identity.is_some() && self.book.identity_by_id(h.identity).is_none();
        let group: &str = if h.group.is_empty() {
            "未分组"
        } else {
            &h.group
        };
        let active = if self.drawer.is_some() {
            self.book.selected == id
        } else {
            self.book.picked == Some(id)
        };
        let title = div()
            .flex()
            .items_center()
            .gap_3()
            .min_w_0()
            .flex_1()
            .child(
                div()
                    .w(px(32.))
                    .h(px(32.))
                    .flex_shrink_0()
                    .rounded_md()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgba(if count > 0 { p.success_bg } else { p.accent_bg }))
                    .child(icons::icon(
                        "server",
                        17.,
                        if count > 0 {
                            p.success_text
                        } else {
                            p.accent_text
                        },
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(h.favorite, |d| {
                                d.child(icons::icon("star-fill", 12., p.warn))
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(h.name.clone()),
                            )
                            .when(missing, |d| {
                                d.child(theme::pill("待重绑", p.danger, p.danger_bg))
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_family(crate::theme::MONO)
                            .text_size(px(12.))
                            .text_color(rgb(p.text_muted))
                            .child(h.label()),
                    ),
            );
        let auth = format!(
            "{}{}",
            self.identity_name(h.identity),
            if h.jump_host.is_some() {
                " · 跳板"
            } else {
                ""
            }
        );
        let actions = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .when(list, |d| {
                d.w(px(166.)).child(
                    Button::new(("go-host", id as usize))
                        .small()
                        .ghost()
                        .label(if missing {
                            "重新绑定".to_owned()
                        } else {
                            match count {
                                0 => "连接".into(),
                                1 => "切回".into(),
                                n => format!("选择 ({n})"),
                            }
                        })
                        .on_click(cx.listener(move |ui, _, w, cx| {
                            cx.stop_propagation();
                            ui.activate_host(id, w, cx);
                        })),
                )
            })
            .when(count > 0 && !missing, |d| {
                d.child(
                    Button::new(("another", id as usize))
                        .small()
                        .ghost()
                        .icon(icons::glyph("plus"))
                        .tooltip("另开连接")
                        .on_click(cx.listener(move |ui, _, w, cx| {
                            cx.stop_propagation();
                            ui.connect_saved_host(id, w, cx)
                        })),
                )
            })
            .child(
                Button::new(("edit-host", id as usize))
                    .ghost()
                    .small()
                    .icon(icons::glyph("edit"))
                    .tooltip("编辑主机")
                    .on_click(cx.listener(move |ui, _, w, cx| {
                        cx.stop_propagation();
                        ui.open_edit_host(id, w, cx)
                    })),
            );
        div()
            .id(("host", id as usize))
            .debug_selector(|| format!("profile-{id}"))
            .flex_1()
            .min_w_0()
            .h_full()
            .cursor_pointer()
            .flex()
            .px_3()
            .gap_3()
            .text_size(px(13.))
            .text_color(rgb(p.text_muted))
            .when(list, |d| d.items_center().border_b_1())
            .when(!list, |d| {
                d.items_center().shadow_sm().rounded_lg().border_1()
            })
            .border_color(rgb(p.border_subtle))
            .bg(rgb(if active { p.selected } else { p.canvas }))
            .hover(|s| s.bg(rgb(theme::p().elevated)))
            .child(title.text_color(rgb(p.text)))
            .when(list, |d| {
                d.child(div().w(px(100.)).truncate().child(group.to_owned()))
                    .when(wide, |d| {
                        d.child(div().w(px(124.)).truncate().child(auth.clone()))
                    })
            })
            .child(actions)
            .on_click(cx.listener(move |ui, _, w, cx| ui.activate_host(id, w, cx)))
    }
}
