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
}

impl Book {
    pub fn new(
        db: library::Result<Library>,
        window: &mut Window,
        cx: &mut Context<EasyCatty>,
    ) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索名称、地址、分组、标签"));
        cx.subscribe(&search, |ui, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                ui.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
        })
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
            scroll: UniformListScrollHandle::new(),
            favorite: false,
            deleting: false,
            quick: false,
            identities: Vec::new(),
            identity: None,
            removing: None,
            remember: false,
            pending: None,
            identity_name: cx.new(|cx| InputState::new(window, cx).placeholder("例如：测试环境")),
            identity_user: cx.new(|cx| InputState::new(window, cx).placeholder("登录用户名")),
            key_path: cx.new(|cx| {
                InputState::new(window, cx).placeholder("留空使用密码；否则填写本机加密私钥路径")
            }),
        };
        book.load(db);
        book
    }

    pub fn load(&mut self, db: library::Result<Library>) {
        self.db = db;
        if let Err(e) = self.refresh() {
            self.rows.clear();
            self.identities.clear();
            self.db = Err(e);
        }
    }

    pub fn library(&self) -> library::Result<&Library> {
        self.db.as_ref().map_err(|e| *e)
    }

    fn refresh(&mut self) -> library::Result<()> {
        self.rows = self.library()?.hosts()?;
        self.identities = self.library()?.identities()?;
        Ok(())
    }

    fn selected(&self) -> Option<&Host> {
        self.rows.iter().find(|h| h.id == self.selected)
    }

    pub fn is_saved(&self) -> bool {
        self.selected != 0
    }

    pub fn is_favorite(&self) -> bool {
        self.favorite
    }

    pub fn selected_name(&self) -> Option<&str> {
        self.selected().map(|h| h.name.as_str())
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

    pub fn select_host(&mut self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        self.book.selected = id;
        self.book.quick = false;
        self.book.deleting = false;
        self.error = None;
        self.book.favorite = self.book.selected().is_some_and(|h| h.favorite);
        self.book.identity = self.book.selected().and_then(|h| h.identity);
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
                        .text_color(rgb(theme::DANGER))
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
                    .ghost()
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

    pub fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        let book = &self.book;
        let query = book.search.read(cx).value().trim().to_lowercase();
        let mut indexes: Vec<_> = (0..book.rows.len())
            .filter(|&i| book.rows[i].matches(&query, book.filter))
            .collect();
        if book.filter == Filter::Recent {
            indexes.sort_by_key(|&i| std::cmp::Reverse(book.rows[i].recent));
        }
        let mut tabs = div()
            .flex()
            .gap_1()
            .p_1()
            .rounded_lg()
            .bg(rgb(theme::CANVAS))
            .border_1()
            .border_color(rgb(theme::BORDER_SUBTLE));
        for (filter, label) in [
            (Filter::All, "全部"),
            (Filter::Favorites, "收藏"),
            (Filter::Recent, "最近"),
        ] {
            let button = Button::new(label).xsmall().label(label);
            let button = if book.filter == filter {
                button.primary()
            } else {
                button.ghost()
            };
            tabs = tabs.child(div().flex_1().child(button.w_full().on_click(cx.listener(
                move |ui, _, _, cx| {
                    ui.book.filter = filter;
                    ui.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                },
            ))));
        }
        let mut left = div()
            .w(px(288.))
            .h_full()
            .p_4()
            .bg(rgb(theme::SIDEBAR))
            .border_r_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::TEXT))
                                    .child("主机库"),
                            )
                            .child(theme::pill(
                                format!("{}", indexes.len()),
                                theme::TEXT_MUTED,
                                theme::INFO_BG,
                            )),
                    )
                    .child(
                        Button::new("new")
                            .small()
                            .label("＋ 新建")
                            .on_click(cx.listener(|ui, _, w, cx| ui.select_host(0, w, cx))),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "host-search".into())
                    .child(Input::new(&book.search).small()),
            )
            .child(tabs);
        let footer = div()
            .pt_3()
            .border_t_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .child(
                Button::new("maintenance")
                    .small()
                    .ghost()
                    .w_full()
                    .label("备份、恢复与诊断")
                    .debug_selector(|| "maintenance".into())
                    .on_click(cx.listener(|ui, _, _, cx| {
                        ui.error = None;
                        ui.page = Page::Maintenance;
                        cx.notify();
                    })),
            );
        if let Err(e) = book.db {
            return left
                .child(div().flex_1().child(theme::alert(e)))
                .child(footer);
        }
        if indexes.is_empty() {
            return left
                .child(
                    div()
                        .flex_1()
                        .py_6()
                        .px_3()
                        .rounded_lg()
                        .bg(rgb(theme::CANVAS))
                        .border_1()
                        .border_color(rgb(theme::BORDER_SUBTLE))
                        .text_xs()
                        .text_color(rgb(theme::TEXT_DIM))
                        .child(if book.rows.is_empty() {
                            "填写右侧信息并保存主机，或直接快速连接。"
                        } else {
                            "没有匹配的主机。"
                        }),
                )
                .child(footer);
        }
        left = left.child(
            uniform_list(
                "hosts",
                indexes.len(),
                cx.processor(move |ui, range: std::ops::Range<usize>, _, cx| {
                    range
                        .filter_map(|index| {
                            let h = ui.book.rows.get(*indexes.get(index)?)?;
                            let id = h.id;
                            let selected = id == ui.book.selected;
                            let missing_id = h
                                .identity
                                .is_some_and(|id| !ui.book.identities.iter().any(|i| i.id == id));
                            let mut meta = div().flex().items_center().gap_1().overflow_hidden();
                            if !h.group.is_empty() {
                                meta = meta.child(theme::chip(h.group.clone(), theme::ACCENT_TEXT));
                            }
                            if !h.tags.is_empty() {
                                meta = meta.child(theme::chip(h.tags.clone(), theme::TEXT_MUTED));
                            }
                            Some(
                                div()
                                    .id(("host", id as usize))
                                    .debug_selector(|| format!("profile-{id}"))
                                    .h(px(78.))
                                    .pb(px(6.))
                                    .child(
                                        div()
                                            .size_full()
                                            .px_3()
                                            .py_2()
                                            .rounded_lg()
                                            .border_1()
                                            .border_color(if selected {
                                                rgba(theme::ACCENT_BORDER)
                                            } else {
                                                rgb(theme::BORDER_SUBTLE).into()
                                            })
                                            .bg(rgb(if selected {
                                                theme::SELECTED
                                            } else {
                                                theme::SURFACE
                                            }))
                                            .hover(|s| s.bg(rgb(theme::ELEVATED)))
                                            .cursor_pointer()
                                            .flex()
                                            .flex_col()
                                            .justify_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_sm()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(rgb(theme::TEXT))
                                                            .child(h.name.clone()),
                                                    )
                                                    .when(h.favorite, |row| {
                                                        row.child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(rgb(theme::WARN))
                                                                .child("★"),
                                                        )
                                                    })
                                                    .when(missing_id, |row| {
                                                        row.child(theme::pill(
                                                            "待重绑",
                                                            theme::DANGER,
                                                            theme::DANGER_BG,
                                                        ))
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .font_family("Consolas")
                                                    .text_xs()
                                                    .text_color(rgb(theme::TEXT_MUTED))
                                                    .child(h.label()),
                                            )
                                            .when(
                                                !h.group.is_empty() || !h.tags.is_empty(),
                                                |card| card.child(meta),
                                            ),
                                    )
                                    .on_click(
                                        cx.listener(move |ui, _, w, cx| ui.select_host(id, w, cx)),
                                    ),
                            )
                        })
                        .collect()
                }),
            )
            .track_scroll(book.scroll.clone())
            .flex_1(),
        );
        left.child(footer)
    }
}
