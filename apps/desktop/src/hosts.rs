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
    filter: Filter,
    pub group_filter: Option<String>,
    compact: bool,
    scroll: UniformListScrollHandle,
    favorite: bool,
    deleting: bool,
    pub quick: bool,
    identities: Vec<Identity>,
    identity: Option<i64>,
    identity_name: Entity<InputState>,
    identity_user: Entity<InputState>,
    key_path: Entity<InputState>,
    removing: Option<i64>,
    pub remember: bool,
    pub pending: Option<Vec<u8>>,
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
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder("搜索主机，或输入 ssh user@host -p 22 回车快连")
        });
        cx.subscribe_in(
            &search,
            window,
            |ui, _, event: &InputEvent, w, cx| match event {
                InputEvent::Change => {
                    ui.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let raw = ui.book.search.read(cx).value().to_string();
                    if let Some(target) = ssh_config::parse_quick_ssh(&raw) {
                        ui.open_quick_prefill(target, w, cx);
                    }
                }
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
            filter: Filter::All,
            group_filter: None,
            compact: false,
            scroll: UniformListScrollHandle::new(),
            favorite: false,
            deleting: false,
            quick: false,
            identities: Vec::new(),
            identity: None,
            removing: None,
            remember: false,
            pending: None,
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

    pub fn host_by_target(&self, target: &Target) -> Option<&Host> {
        self.rows.iter().find(|h| h.target == *target)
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
        Target {
            host: self.host.read(cx).value().trim().to_owned(),
            port: self.port.read(cx).value().trim().parse().unwrap_or(0),
            user: self.user.read(cx).value().trim().to_owned(),
            pin: self.pin.read(cx).value().trim().to_owned(),
        }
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
        let id = self
            .book
            .rows
            .iter()
            .find(|h| {
                h.target == c.target
                    && h.identity == c.identity
                    && c.profile.is_none_or(|id| id == h.id)
            })
            .map_or(0, |h| h.id);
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
        self.book.selected = id;
        self.book.quick = false;
        self.book.deleting = false;
        self.error = None;
        self.book.favorite = self.book.selected().is_some_and(|h| h.favorite);
        self.book.identity = self.book.selected().and_then(|h| h.identity);
        self.book.jump_host = self.book.selected().and_then(|h| h.jump_host);
        let h = self.book.selected();
        let port = h.map(|h| h.target.port).unwrap_or(22).to_string();
        for (field, value) in [
            (&self.host, h.map_or("", |h| h.target.host.as_str())),
            (&self.port, port.as_str()),
            (&self.user, h.map_or("", |h| h.target.user.as_str())),
            (&self.pin, h.map_or("", |h| h.target.pin.as_str())),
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
        target.validate()?;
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
        } else {
            self.book.quick = true;
        }
    }

    pub fn host_actions(&self, cx: &mut Context<Self>) -> Div {
        let mut actions = div().flex().items_center().gap_2();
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
        actions = actions
            .child(
                Button::new("save")
                    .flex_1()
                    .small()
                    .label(if self.book.selected == 0 {
                        "保存主机"
                    } else {
                        "保存修改"
                    })
                    .on_click(cx.listener(|ui, _, _, cx| {
                        ui.error = ui.save_host(false, cx).err();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("star")
                    .small()
                    .label(if self.book.favorite {
                        "★ 已收藏"
                    } else {
                        "☆ 收藏"
                    })
                    .on_click(cx.listener(|ui, _, _, cx| {
                        ui.book.favorite = !ui.book.favorite;
                        cx.notify();
                    })),
            );
        if self.book.selected != 0 {
            actions = actions.child(
                Button::new("delete")
                    .small()
                    .ghost()
                    .label("删除")
                    .on_click(cx.listener(|ui, _, _, cx| {
                        ui.book.deleting = true;
                        cx.notify();
                    })),
            );
        }
        actions
    }

    pub fn nav_rail(&self, cx: &mut Context<Self>) -> Div {
        let book = &self.book;
        let on_hosts = matches!(self.page, Page::Form) && !self.queue_visible;
        let groups = book.groups();
        let nav_row = |id: &'static str,
                       icon_name: &'static str,
                       label: &'static str,
                       badge: Option<String>,
                       active: bool| {
            div()
                .id(id)
                .h(px(36.))
                .px(px(10.))
                .rounded_lg()
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .bg(rgb(if active {
                    theme::p().selected
                } else {
                    theme::p().sidebar
                }))
                .hover(|s| {
                    if active {
                        s.bg(rgb(theme::p().selected))
                    } else {
                        s.bg(rgb(theme::p().elevated))
                    }
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(div().w(px(3.)).h(px(16.)).rounded_full().bg(if active {
                            rgb(theme::p().accent)
                        } else {
                            rgb(theme::p().sidebar)
                        }))
                        .child(icons::icon(
                            icon_name,
                            15.,
                            if active {
                                theme::p().accent_text
                            } else {
                                theme::p().text_muted
                            },
                        ))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(if active {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(rgb(if active {
                                    theme::p().text
                                } else {
                                    theme::p().text_muted
                                }))
                                .child(label),
                        ),
                )
                .when_some(badge, |row, count| {
                    row.child(
                        div()
                            .px(px(7.))
                            .py(px(1.))
                            .rounded_full()
                            .bg(if active {
                                rgba(theme::p().accent_bg)
                            } else {
                                rgb(theme::p().elevated).into()
                            })
                            .font_family(crate::theme::MONO)
                            .text_xs()
                            .text_color(rgb(if active {
                                theme::p().accent_text
                            } else {
                                theme::p().text_dim
                            }))
                            .child(count),
                    )
                })
        };
        let active_jobs = self.jobs.iter().filter(|t| t.state.active()).count();
        let mut middle = div()
            .id("nav-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_5();
        if !groups.is_empty() {
            let mut group_list = div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().px_3().pb_1().child(theme::section_label("主机分组")));
            for (idx, (group, count)) in groups.into_iter().enumerate() {
                let active = on_hosts && book.group_filter.as_deref() == Some(group.as_str());
                let title = if group.is_empty() {
                    "未分组".to_owned()
                } else {
                    group.clone()
                };
                group_list = group_list.child(
                    div()
                        .id(("nav-group", idx))
                        .h(px(32.))
                        .px(px(10.))
                        .rounded_lg()
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .bg(rgb(if active {
                            theme::p().selected
                        } else {
                            theme::p().sidebar
                        }))
                        .hover(|s| {
                            if active {
                                s.bg(rgb(theme::p().selected))
                            } else {
                                s.bg(rgb(theme::p().elevated))
                            }
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(icons::icon(
                                    "folder",
                                    13.,
                                    if active {
                                        theme::p().accent_text
                                    } else {
                                        theme::p().text_dim
                                    },
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(rgb(if active {
                                            theme::p().text
                                        } else {
                                            theme::p().text_muted
                                        }))
                                        .child(title),
                                ),
                        )
                        .child(
                            div()
                                .font_family(crate::theme::MONO)
                                .text_xs()
                                .text_color(rgb(if active {
                                    theme::p().accent_text
                                } else {
                                    theme::p().text_dim
                                }))
                                .child(count.to_string()),
                        )
                        .on_click(cx.listener(move |ui, _, _, cx| {
                            ui.queue_visible = false;
                            ui.page = Page::Form;
                            ui.error = None;
                            ui.book.filter = Filter::All;
                            ui.book.group_filter = Some(group.clone());
                            ui.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
                            cx.notify();
                        })),
                );
            }
            middle = middle.child(group_list);
        }
        if !self.tabs.is_empty() {
            let mut sessions = div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().px_3().pb_1().child(theme::section_label("活跃会话")));
            for tab in &self.tabs {
                let id = tab.id;
                let title = tab
                    .connection
                    .as_ref()
                    .map_or("离线演示", |c| c.target.host.as_str())
                    .to_owned();
                sessions = sessions.child(
                    div()
                        .id(("nav-tab", id as usize))
                        .h(px(32.))
                        .px(px(10.))
                        .rounded_lg()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(theme::p().elevated)))
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(theme::dot(if tab.online {
                            theme::p().success
                        } else {
                            theme::p().danger
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(rgb(if tab.online {
                                    theme::p().text_muted
                                } else {
                                    theme::p().danger
                                }))
                                .child(format!("{id} · {title}")),
                        )
                        .on_click(cx.listener(move |ui, _, _, cx| ui.switch(id, cx))),
                );
            }
            middle = middle.child(sessions);
        }
        div()
            .w(px(224.))
            .h_full()
            .flex_shrink_0()
            .p_3()
            .pt_4()
            .bg(rgb(theme::p().sidebar))
            .border_r_1()
            .border_color(rgb(theme::p().border_subtle))
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        nav_row(
                            "nav-hosts",
                            "server",
                            "主机",
                            Some(book.host_count().to_string()),
                            on_hosts && book.group_filter.is_none(),
                        )
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.queue_visible = false;
                            ui.page = Page::Form;
                            ui.error = None;
                            ui.book.group_filter = None;
                            ui.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
                            cx.notify();
                        })),
                    )
                    .child(
                        nav_row(
                            "nav-snippets",
                            "code",
                            "命令片段",
                            (book.snippet_count() > 0).then(|| book.snippet_count().to_string()),
                            matches!(self.page, Page::Snippets) && !self.queue_visible,
                        )
                        .on_click(cx.listener(|ui, _, _, cx| ui.open_snippets(cx))),
                    )
                    .child(
                        nav_row(
                            "nav-tunnels",
                            "plug",
                            "端口转发",
                            if !self.tunnels.is_empty() {
                                Some(self.tunnels.len().to_string())
                            } else if !book.tunnel_rules.is_empty() {
                                Some(book.tunnel_rules.len().to_string())
                            } else {
                                None
                            },
                            matches!(self.page, Page::Tunnels) && !self.queue_visible,
                        )
                        .on_click(cx.listener(|ui, _, _, cx| ui.open_tunnels(cx))),
                    )
                    .child(
                        nav_row(
                            "nav-identities",
                            "key",
                            "身份与密钥",
                            Some(book.identity_count().to_string()),
                            matches!(self.page, Page::Identities) && !self.queue_visible,
                        )
                        .on_click(cx.listener(|ui, _, w, cx| {
                            ui.queue_visible = false;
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
                        nav_row(
                            "nav-transfers",
                            "transfer",
                            "传输中心",
                            (active_jobs > 0).then(|| active_jobs.to_string()),
                            self.queue_visible,
                        )
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.error = None;
                            ui.queue_visible = true;
                            cx.notify();
                        })),
                    )
                    .child(
                        nav_row(
                            "nav-maintenance",
                            "shield",
                            "备份与诊断",
                            None,
                            matches!(self.page, Page::Maintenance) && !self.queue_visible,
                        )
                        .debug_selector(|| "maintenance".into())
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.queue_visible = false;
                            ui.error = None;
                            ui.page = Page::Maintenance;
                            cx.notify();
                        })),
                    ),
            )
            .child(middle)
            .child(
                div()
                    .pt_3()
                    .px_2()
                    .border_t_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(theme::dot(if book.db.is_ok() {
                                theme::p().success
                            } else {
                                theme::p().danger
                            }))
                            .child(div().text_xs().text_color(rgb(theme::p().text_dim)).child(
                                if book.db.is_ok() {
                                    "本地库就绪"
                                } else {
                                    "本地库异常"
                                },
                            )),
                    )
                    .child(
                        div()
                            .font_family(crate::theme::MONO)
                            .text_xs()
                            .text_color(rgb(theme::p().text_dim))
                            .child(concat!("v", env!("CARGO_PKG_VERSION"))),
                    ),
            )
    }

    pub fn host_hub(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let book = &self.book;
        let query = book.search.read(cx).value().trim().to_lowercase();
        let group_filter = book.group_filter.as_deref();
        let mut indexes: Vec<_> = (0..book.rows.len())
            .filter(|&i| {
                let h = &book.rows[i];
                group_filter.is_none_or(|g| h.group == g) && h.matches(&query, book.filter)
            })
            .collect();
        if book.filter == Filter::Recent {
            indexes.sort_by_key(|&i| std::cmp::Reverse(book.rows[i].recent));
        }
        let heading = match group_filter {
            Some("") => "未分组主机".to_owned(),
            Some(g) => g.to_owned(),
            None => "主机".to_owned(),
        };
        let fav_count = book.favorite_count();
        let segment = |id: &'static str, label: String, active: bool| {
            div()
                .id(id)
                .h(px(28.))
                .px_3()
                .rounded_md()
                .cursor_pointer()
                .flex()
                .items_center()
                .text_xs()
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(rgb(if active {
                    theme::p().text
                } else {
                    theme::p().text_muted
                }))
                .bg(rgb(if active {
                    theme::p().elevated
                } else {
                    theme::p().surface
                }))
                .hover(|s| {
                    if active {
                        s.bg(rgb(theme::p().elevated))
                    } else {
                        s.text_color(rgb(theme::p().text))
                    }
                })
                .child(label)
        };
        let view_btn = |id: &'static str, icon_name: &'static str, active: bool| {
            div()
                .id(id)
                .w(px(28.))
                .h(px(28.))
                .rounded_md()
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(if active {
                    theme::p().elevated
                } else {
                    theme::p().surface
                }))
                .hover(|s| s.bg(rgb(theme::p().elevated)))
                .child(icons::icon(
                    icon_name,
                    14.,
                    if active {
                        theme::p().text
                    } else {
                        theme::p().text_dim
                    },
                ))
        };
        let header = div()
            .flex_shrink_0()
            .px_6()
            .py_4()
            .bg(rgb(theme::p().canvas))
            .border_b_1()
            .border_color(rgb(theme::p().border_subtle))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::p().text))
                                    .truncate()
                                    .child(heading),
                            )
                            .child(theme::pill(
                                format!("{} 台", indexes.len()),
                                theme::p().text_muted,
                                theme::p().accent_bg,
                            ))
                            .when(group_filter.is_some(), |row| {
                                row.child(
                                    Button::new("clear-group")
                                        .xsmall()
                                        .ghost()
                                        .label("查看全部")
                                        .on_click(cx.listener(|ui, _, _, cx| {
                                            ui.book.group_filter = None;
                                            ui.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_shrink_0()
                            .child(
                                div()
                                    .id("hub-local-terminal")
                                    .h(px(32.))
                                    .px_3()
                                    .rounded_lg()
                                    .bg(rgb(theme::p().surface))
                                    .border_1()
                                    .border_color(rgb(theme::p().border))
                                    .hover(|s| s.bg(rgb(theme::p().elevated)))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(icons::icon("terminal", 13., theme::p().success))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(theme::p().text))
                                            .child("本地终端"),
                                    )
                                    .on_click(
                                        cx.listener(|ui, _, _, cx| ui.open_local_terminal(cx)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("hub-import-ssh")
                                    .h(px(32.))
                                    .px_3()
                                    .rounded_lg()
                                    .bg(rgb(theme::p().surface))
                                    .border_1()
                                    .border_color(rgb(theme::p().border))
                                    .hover(|s| s.bg(rgb(theme::p().elevated)))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(icons::icon("import", 13., theme::p().info))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(theme::p().text))
                                            .child("导入 SSH"),
                                    )
                                    .on_click(cx.listener(|ui, _, _, cx| ui.open_ssh_import(cx))),
                            )
                            .child(
                                div()
                                    .id("quick-connect")
                                    .h(px(32.))
                                    .px_3()
                                    .rounded_lg()
                                    .bg(rgb(theme::p().surface))
                                    .border_1()
                                    .border_color(rgb(theme::p().border))
                                    .hover(|s| s.bg(rgb(theme::p().elevated)))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(icons::icon("bolt", 13., theme::p().accent_text))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(theme::p().text))
                                            .child("快速连接"),
                                    )
                                    .on_click(
                                        cx.listener(|ui, _, w, cx| ui.open_quick_connect(w, cx)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("new")
                                    .h(px(32.))
                                    .px_3()
                                    .rounded_lg()
                                    .bg(rgb(theme::p().accent))
                                    .hover(|s| s.bg(rgb(theme::p().accent_hover)))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(icons::icon("plus", 13., 0xffffff))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(0xffffff))
                                            .child("新建主机"),
                                    )
                                    .on_click(cx.listener(|ui, _, w, cx| ui.open_new_host(w, cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .p(px(3.))
                            .rounded_lg()
                            .bg(rgb(theme::p().surface))
                            .border_1()
                            .border_color(rgb(theme::p().border_subtle))
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .flex_shrink_0()
                            .child(
                                segment("seg-all", "全部".into(), book.filter == Filter::All)
                                    .on_click(cx.listener(|ui, _, _, cx| {
                                        ui.book.filter = Filter::All;
                                        ui.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                segment(
                                    "seg-fav",
                                    if fav_count > 0 {
                                        format!("收藏 {fav_count}")
                                    } else {
                                        "收藏".into()
                                    },
                                    book.filter == Filter::Favorites,
                                )
                                .on_click(cx.listener(
                                    |ui, _, _, cx| {
                                        ui.book.filter = Filter::Favorites;
                                        ui.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                segment("seg-recent", "最近".into(), book.filter == Filter::Recent)
                                    .on_click(cx.listener(|ui, _, _, cx| {
                                        ui.book.filter = Filter::Recent;
                                        ui.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(120.))
                                    .max_w(px(320.))
                                    .debug_selector(|| "host-search".into())
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .pl(px(10.))
                                    .rounded_lg()
                                    .bg(rgb(theme::p().input_bg))
                                    .border_1()
                                    .border_color(rgb(theme::p().border_subtle))
                                    .child(icons::icon("search", 14., theme::p().text_dim))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(Input::new(&book.search).appearance(false)),
                                    ),
                            )
                            .child(
                                div()
                                    .p(px(3.))
                                    .rounded_lg()
                                    .bg(rgb(theme::p().surface))
                                    .border_1()
                                    .border_color(rgb(theme::p().border_subtle))
                                    .flex()
                                    .items_center()
                                    .gap(px(2.))
                                    .flex_shrink_0()
                                    .child(view_btn("view-grid", "grid", !book.compact).on_click(
                                        cx.listener(|ui, _, _, cx| {
                                            ui.book.compact = false;
                                            ui.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
                                            cx.notify();
                                        }),
                                    ))
                                    .child(view_btn("view-list", "list", book.compact).on_click(
                                        cx.listener(|ui, _, _, cx| {
                                            ui.book.compact = true;
                                            ui.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
                                            cx.notify();
                                        }),
                                    )),
                            ),
                    ),
            );
        let stage = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(rgb(theme::p().canvas))
            .flex()
            .flex_col()
            .child(header);
        if let Err(e) = book.db {
            return stage.child(div().p_6().child(theme::alert(e)));
        }
        if indexes.is_empty() {
            let empty_book = book.rows.is_empty();
            let (title, desc) = if empty_book {
                (
                    "开始管理你的 SSH 主机",
                    "保存常用服务器地址、分组与核实后的主机指纹，随时一键打开终端与文件传输；也可以直接发起临时连接。",
                )
            } else {
                (
                    "没有匹配的主机",
                    "当前筛选或搜索条件下没有结果，可以清空条件或新建一台主机。",
                )
            };
            return stage.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_6()
                    .child(
                        div()
                            .w(px(420.))
                            .p_6()
                            .rounded_2xl()
                            .bg(rgb(theme::p().surface))
                            .border_1()
                            .border_color(rgb(theme::p().border_subtle))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .w(px(54.))
                                    .h(px(54.))
                                    .rounded_2xl()
                                    .bg(rgba(theme::p().accent_bg))
                                    .border_1()
                                    .border_color(rgba(theme::p().accent_border))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icons::icon("server", 24., theme::p().accent_text)),
                            )
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::p().text))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(theme::p().text_muted))
                                    .text_center()
                                    .child(desc),
                            )
                            .when(empty_book, |box_| {
                                box_.child(
                                    div()
                                        .pt_2()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            Button::new("empty-new-host")
                                                .small()
                                                .primary()
                                                .label("＋ 添加第一台主机")
                                                .on_click(cx.listener(|ui, _, w, cx| {
                                                    ui.open_new_host(w, cx)
                                                })),
                                        )
                                        .child(
                                            Button::new("empty-quick")
                                                .small()
                                                .label("快速连接")
                                                .on_click(cx.listener(|ui, _, w, cx| {
                                                    ui.open_quick_connect(w, cx)
                                                })),
                                        ),
                                )
                            })
                            .when(!empty_book, |box_| {
                                box_.child(
                                    div().pt_2().child(
                                        Button::new("empty-reset")
                                            .small()
                                            .label("清空筛选条件")
                                            .on_click(cx.listener(|ui, _, w, cx| {
                                                ui.book.group_filter = None;
                                                ui.book.filter = Filter::All;
                                                ui.book
                                                    .search
                                                    .update(cx, |s, cx| s.set_value("", w, cx));
                                                cx.notify();
                                            })),
                                    ),
                                )
                            }),
                    ),
            );
        }
        if book.compact {
            return stage.child(
                div().flex_1().min_h_0().py_4().child(
                    uniform_list(
                        "hosts-list",
                        indexes.len(),
                        cx.processor(move |ui, range: std::ops::Range<usize>, _, cx| {
                            range
                                .filter_map(|index| {
                                    let h = ui.book.rows.get(*indexes.get(index)?)?;
                                    Some(ui.host_list_row(h, cx))
                                })
                                .collect()
                        }),
                    )
                    .track_scroll(book.scroll.clone())
                    .size_full(),
                ),
            );
        }
        let vw = f32::from(window.viewport_size().width);
        let drawer_w = if self.drawer.is_some() { 396. } else { 0. };
        let avail = (vw - 224. - drawer_w - 48.).max(260.);
        let cols = if avail >= 880. {
            3
        } else if avail >= 560. {
            2
        } else {
            1
        };
        let row_count = indexes.len().div_ceil(cols);
        stage.child(
            div().flex_1().min_h_0().py_4().child(
                uniform_list(
                    "hosts-grid",
                    row_count,
                    cx.processor(move |ui, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|row_idx| {
                                let start = row_idx * cols;
                                let mut row = div()
                                    .w_full()
                                    .h(px(166.))
                                    .px_6()
                                    .pb(px(14.))
                                    .flex()
                                    .gap(px(14.));
                                for col in 0..cols {
                                    if let Some(h) =
                                        indexes.get(start + col).and_then(|&i| ui.book.rows.get(i))
                                    {
                                        row = row.child(ui.host_card(h, cx));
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

    fn host_card(&self, h: &Host, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = h.id;
        let selected = self.drawer == Some(Drawer::EditHost) && id == self.book.selected;
        let missing_id = h
            .identity
            .is_some_and(|id| !self.book.identities.iter().any(|i| i.id == id));
        let auth_tag = self.identity_name(h.identity).to_owned();
        let (tone_fg, tone_bg, tone_border) = theme::badge_tone(&h.name);
        let mut chips = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .overflow_hidden()
            .h(px(22.));
        if !h.group.is_empty() {
            chips = chips.child(theme::chip(h.group.clone(), theme::p().accent_text));
        }
        chips = chips.child(theme::chip(auth_tag, theme::p().text_muted));
        if h.remembered {
            chips = chips.child(theme::pill(
                "已记凭据",
                theme::p().success_text,
                theme::p().success_bg,
            ));
        }
        if h.jump_host.is_some() {
            chips = chips.child(theme::pill("经跳板", theme::p().info, theme::p().info_bg));
        }
        div()
            .id(("host", id as usize))
            .debug_selector(|| format!("profile-{id}"))
            .flex_1()
            .min_w_0()
            .h_full()
            .p_4()
            .rounded_xl()
            .border_1()
            .border_color(if selected {
                rgba(theme::p().accent_border)
            } else {
                rgb(theme::p().border_subtle).into()
            })
            .bg(rgb(if selected {
                theme::p().selected
            } else {
                theme::p().surface
            }))
            .hover(|s| {
                s.border_color(if selected {
                    rgba(theme::p().accent_border)
                } else {
                    rgb(theme::p().border).into()
                })
                .bg(rgb(if selected {
                    theme::p().selected
                } else {
                    theme::p().elevated
                }))
            })
            .cursor_pointer()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .w(px(38.))
                            .h(px(38.))
                            .rounded_lg()
                            .flex_shrink_0()
                            .bg(rgba(tone_bg))
                            .border_1()
                            .border_color(rgba(tone_border))
                            .flex()
                            .items_center()
                            .justify_center()
                            .font_family(crate::theme::MONO)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_xs()
                            .text_color(rgb(tone_fg))
                            .child(theme::monogram(&h.name)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(theme::p().text))
                                            .child(h.name.clone()),
                                    )
                                    .when(h.favorite, |r| {
                                        r.child(icons::icon("star-fill", 13., theme::p().warn))
                                    })
                                    .when(missing_id, |r| {
                                        r.child(theme::pill(
                                            "待重绑",
                                            theme::p().danger,
                                            theme::p().danger_bg,
                                        ))
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .font_family(crate::theme::MONO)
                                    .text_xs()
                                    .text_color(rgb(theme::p().text_muted))
                                    .child(h.label()),
                            ),
                    ),
            )
            .child(chips)
            .child(
                div()
                    .mt_auto()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .id(("edit-card", id as usize))
                            .h(px(26.))
                            .px_2()
                            .rounded_md()
                            .hover(|s| s.bg(rgb(theme::p().canvas)))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(icons::icon("edit", 12., theme::p().text_muted))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(theme::p().text_muted))
                                    .child("编辑"),
                            )
                            .on_click(cx.listener(move |ui, _, w, cx| {
                                cx.stop_propagation();
                                ui.open_edit_host(id, w, cx);
                            })),
                    )
                    .child(
                        div()
                            .id(("connect-card", id as usize))
                            .h(px(26.))
                            .px_3()
                            .rounded_md()
                            .bg(rgba(theme::p().accent_bg))
                            .border_1()
                            .border_color(rgba(theme::p().accent_border))
                            .hover(|s| s.bg(rgb(theme::p().accent)))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(icons::icon("plug", 12., theme::p().text))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(theme::p().text))
                                    .child("连接"),
                            )
                            .on_click(cx.listener(move |ui, _, w, cx| {
                                cx.stop_propagation();
                                ui.connect_saved_host(id, w, cx);
                            })),
                    ),
            )
            .on_click(cx.listener(move |ui, _, w, cx| ui.open_edit_host(id, w, cx)))
    }

    fn host_list_row(&self, h: &Host, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = h.id;
        let selected = self.drawer == Some(Drawer::EditHost) && id == self.book.selected;
        let missing_id = h
            .identity
            .is_some_and(|id| !self.book.identities.iter().any(|i| i.id == id));
        let auth_tag = self.identity_name(h.identity).to_owned();
        let (tone_fg, tone_bg, tone_border) = theme::badge_tone(&h.name);
        let mut tags = div().flex().items_center().gap(px(6.)).flex_shrink_0();
        if !h.group.is_empty() {
            tags = tags.child(theme::chip(h.group.clone(), theme::p().accent_text));
        }
        tags = tags.child(theme::chip(auth_tag, theme::p().text_muted));
        if h.remembered {
            tags = tags.child(theme::pill(
                "已记凭据",
                theme::p().success_text,
                theme::p().success_bg,
            ));
        }
        div()
            .id(("host", id as usize))
            .debug_selector(|| format!("profile-{id}"))
            .w_full()
            .h(px(58.))
            .px_6()
            .pb(px(6.))
            .child(
                div()
                    .size_full()
                    .px_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(if selected {
                        rgba(theme::p().accent_border)
                    } else {
                        rgb(theme::p().border_subtle).into()
                    })
                    .bg(rgb(if selected {
                        theme::p().selected
                    } else {
                        theme::p().surface
                    }))
                    .hover(|s| s.bg(rgb(theme::p().elevated)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .w(px(30.))
                            .h(px(30.))
                            .rounded_md()
                            .flex_shrink_0()
                            .bg(rgba(tone_bg))
                            .border_1()
                            .border_color(rgba(tone_border))
                            .flex()
                            .items_center()
                            .justify_center()
                            .font_family(crate::theme::MONO)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_xs()
                            .text_color(rgb(tone_fg))
                            .child(theme::monogram(&h.name)),
                    )
                    .child(
                        div()
                            .w(px(180.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(theme::p().text))
                                    .child(h.name.clone()),
                            )
                            .when(h.favorite, |r| {
                                r.child(icons::icon("star-fill", 12., theme::p().warn))
                            })
                            .when(missing_id, |r| {
                                r.child(theme::pill(
                                    "待重绑",
                                    theme::p().danger,
                                    theme::p().danger_bg,
                                ))
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(crate::theme::MONO)
                            .text_xs()
                            .text_color(rgb(theme::p().text_muted))
                            .child(h.label()),
                    )
                    .child(tags)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .flex_shrink_0()
                            .child(
                                div()
                                    .id(("edit-row", id as usize))
                                    .h(px(26.))
                                    .px_2()
                                    .rounded_md()
                                    .hover(|s| s.bg(rgb(theme::p().canvas)))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .text_color(rgb(theme::p().text_muted))
                                    .child("编辑")
                                    .on_click(cx.listener(move |ui, _, w, cx| {
                                        cx.stop_propagation();
                                        ui.open_edit_host(id, w, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id(("connect-row", id as usize))
                                    .h(px(26.))
                                    .px_3()
                                    .rounded_md()
                                    .bg(rgba(theme::p().accent_bg))
                                    .border_1()
                                    .border_color(rgba(theme::p().accent_border))
                                    .hover(|s| s.bg(rgb(theme::p().accent)))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(theme::p().text))
                                    .child("连接")
                                    .on_click(cx.listener(move |ui, _, w, cx| {
                                        cx.stop_propagation();
                                        ui.connect_saved_host(id, w, cx);
                                    })),
                            ),
                    ),
            )
            .on_click(cx.listener(move |ui, _, w, cx| ui.open_edit_host(id, w, cx)))
    }
}
