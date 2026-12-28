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

    pub fn nav_rail(&self, cx: &mut Context<Self>) -> Div {
        let book = &self.book;
        let on_hosts = matches!(self.page, Page::Form);
        let nav_row =
            |id: &'static str, label: &'static str, badge: Option<String>, active: bool| {
                div()
                    .id(id)
                    .px_3()
                    .py(px(7.))
                    .rounded_lg()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .border_1()
                    .border_color(if active {
                        rgba(theme::ACCENT_BORDER)
                    } else {
                        rgb(theme::SIDEBAR).into()
                    })
                    .bg(rgb(if active {
                        theme::SELECTED
                    } else {
                        theme::SIDEBAR
                    }))
                    .hover(|s| s.bg(rgb(theme::ELEVATED)))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(rgb(if active {
                                theme::TEXT
                            } else {
                                theme::TEXT_MUTED
                            }))
                            .child(label),
                    )
                    .when_some(badge, |row, count| {
                        row.child(
                            div()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded_full()
                                .bg(rgb(theme::ELEVATED))
                                .font_family("Consolas")
                                .text_xs()
                                .text_color(rgb(if active {
                                    theme::ACCENT_TEXT
                                } else {
                                    theme::TEXT_DIM
                                }))
                                .child(count),
                        )
                    })
            };
        let active_jobs = self.jobs.iter().filter(|t| t.state.active()).count();
        div()
            .w(px(208.))
            .h_full()
            .flex_shrink_0()
            .p_3()
            .bg(rgb(theme::SIDEBAR))
            .border_r_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .px_3()
                            .pb_1()
                            .child(theme::section_label("主机工作台")),
                    )
                    .child(
                        nav_row(
                            "nav-all",
                            "全部主机",
                            Some(book.host_count().to_string()),
                            on_hosts && book.filter == Filter::All,
                        )
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.page = Page::Form;
                            ui.error = None;
                            ui.book.filter = Filter::All;
                            ui.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
                            cx.notify();
                        })),
                    )
                    .child(
                        nav_row(
                            "nav-fav",
                            "星标收藏",
                            Some(book.favorite_count().to_string()),
                            on_hosts && book.filter == Filter::Favorites,
                        )
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.page = Page::Form;
                            ui.error = None;
                            ui.book.filter = Filter::Favorites;
                            ui.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
                            cx.notify();
                        })),
                    )
                    .child(
                        nav_row(
                            "nav-recent",
                            "最近连接",
                            None,
                            on_hosts && book.filter == Filter::Recent,
                        )
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.page = Page::Form;
                            ui.error = None;
                            ui.book.filter = Filter::Recent;
                            ui.book.scroll.scroll_to_item(0, ScrollStrategy::Top);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .px_3()
                            .pb_1()
                            .child(theme::section_label("凭据与管理")),
                    )
                    .child(
                        nav_row(
                            "nav-identities",
                            "身份与密钥",
                            Some(book.identity_count().to_string()),
                            matches!(self.page, Page::Identities),
                        )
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
                        nav_row(
                            "nav-transfers",
                            "传输队列",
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
                            "备份与诊断",
                            None,
                            matches!(self.page, Page::Maintenance),
                        )
                        .debug_selector(|| "maintenance".into())
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.error = None;
                            ui.page = Page::Maintenance;
                            cx.notify();
                        })),
                    ),
            )
            .child(div().flex_1())
            .child(
                div()
                    .pt_3()
                    .px_2()
                    .border_t_1()
                    .border_color(rgb(theme::BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(theme::dot(if book.db.is_ok() {
                                theme::ACCENT
                            } else {
                                theme::DANGER
                            }))
                            .child(div().text_xs().text_color(rgb(theme::TEXT_DIM)).child(
                                if book.db.is_ok() {
                                    "本地库就绪"
                                } else {
                                    "本地库异常"
                                },
                            )),
                    )
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_xs()
                            .text_color(rgb(theme::TEXT_DIM))
                            .child(concat!("v", env!("CARGO_PKG_VERSION"))),
                    ),
            )
    }

    pub fn host_hub(&self, cx: &mut Context<Self>) -> Div {
        let book = &self.book;
        let query = book.search.read(cx).value().trim().to_lowercase();
        let mut indexes: Vec<_> = (0..book.rows.len())
            .filter(|&i| book.rows[i].matches(&query, book.filter))
            .collect();
        if book.filter == Filter::Recent {
            indexes.sort_by_key(|&i| std::cmp::Reverse(book.rows[i].recent));
        }
        let heading = match book.filter {
            Filter::All => "全部主机",
            Filter::Favorites => "星标收藏",
            Filter::Recent => "最近连接",
        };
        let toolbar = div()
            .h(px(54.))
            .flex_shrink_0()
            .px_5()
            .bg(rgb(theme::CHROME))
            .border_b_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT))
                            .child(heading),
                    )
                    .child(theme::pill(
                        format!("{}", indexes.len()),
                        theme::TEXT_MUTED,
                        theme::INFO_BG,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .debug_selector(|| "host-search".into())
                    .child(Input::new(&book.search).small()),
            )
            .child(
                Button::new("new")
                    .small()
                    .primary()
                    .label("＋ 新建主机")
                    .on_click(cx.listener(|ui, _, w, cx| ui.select_host(0, w, cx))),
            );
        let stage = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(rgb(theme::CANVAS))
            .flex()
            .flex_col()
            .child(toolbar);
        if let Err(e) = book.db {
            return stage.child(div().p_5().child(theme::alert(e)));
        }
        if indexes.is_empty() {
            let (title, desc) = if book.rows.is_empty() {
                (
                    "暂无已保存主机",
                    "在右侧面板填写主机地址、用户名与指纹即可立即连接，或保存常用服务器到主机库。",
                )
            } else {
                ("没有匹配的主机", "尝试调整搜索关键词或切换左侧筛选分类。")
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
                            .max_w(px(400.))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .w(px(48.))
                                    .h(px(48.))
                                    .rounded_xl()
                                    .bg(rgba(theme::ACCENT_BG))
                                    .border_1()
                                    .border_color(rgba(theme::ACCENT_BORDER))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .font_family("Consolas")
                                    .font_weight(FontWeight::BOLD)
                                    .text_lg()
                                    .text_color(rgb(theme::ACCENT_TEXT))
                                    .child(">_"),
                            )
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::TEXT))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .text_center()
                                    .child(desc),
                            )
                            .child(
                                div()
                                    .pt_2()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(theme::chip("独立会话守护", theme::TEXT_MUTED))
                                    .child(theme::chip("DPAPI 凭据保护", theme::TEXT_MUTED))
                                    .child(theme::chip("同连接 SFTP", theme::TEXT_MUTED)),
                            ),
                    ),
            );
        }
        stage.child(
            div().flex_1().min_h_0().py_3().child(
                uniform_list(
                    "hosts",
                    indexes.len(),
                    cx.processor(move |ui, range: std::ops::Range<usize>, _, cx| {
                        range
                            .filter_map(|index| {
                                let h = ui.book.rows.get(*indexes.get(index)?)?;
                                let id = h.id;
                                let selected = id == ui.book.selected;
                                let missing_id = h.identity.is_some_and(|id| {
                                    !ui.book.identities.iter().any(|i| i.id == id)
                                });
                                let auth_tag = ui.identity_name(h.identity).to_owned();
                                let badge_text = theme::monogram(&h.name);
                                let mut tags = div().flex().items_center().gap_1();
                                if !h.group.is_empty() {
                                    tags = tags
                                        .child(theme::chip(h.group.clone(), theme::ACCENT_TEXT));
                                }
                                if !h.tags.is_empty() {
                                    tags =
                                        tags.child(theme::chip(h.tags.clone(), theme::TEXT_MUTED));
                                }
                                Some(
                                    div()
                                        .id(("host", id as usize))
                                        .debug_selector(|| format!("profile-{id}"))
                                        .h(px(68.))
                                        .px_5()
                                        .pb(px(6.))
                                        .child(
                                            div()
                                                .size_full()
                                                .px_3()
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
                                                .items_center()
                                                .gap_3()
                                                .child(
                                                    div()
                                                        .w(px(34.))
                                                        .h(px(34.))
                                                        .rounded_lg()
                                                        .flex_shrink_0()
                                                        .bg(rgba(if selected {
                                                            theme::ACCENT_BG
                                                        } else {
                                                            theme::INFO_BG
                                                        }))
                                                        .border_1()
                                                        .border_color(if selected {
                                                            rgba(theme::ACCENT_BORDER)
                                                        } else {
                                                            rgb(theme::BORDER_SUBTLE).into()
                                                        })
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .font_family("Consolas")
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_xs()
                                                        .text_color(rgb(if selected {
                                                            theme::ACCENT_TEXT
                                                        } else {
                                                            theme::INFO
                                                        }))
                                                        .child(badge_text),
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
                                                                .child(
                                                                    div()
                                                                        .truncate()
                                                                        .text_sm()
                                                                        .font_weight(
                                                                            FontWeight::MEDIUM,
                                                                        )
                                                                        .text_color(rgb(
                                                                            theme::TEXT,
                                                                        ))
                                                                        .child(h.name.clone()),
                                                                )
                                                                .when(h.favorite, |r| {
                                                                    r.child(
                                                                        div()
                                                                            .text_xs()
                                                                            .text_color(rgb(
                                                                                theme::WARN,
                                                                            ))
                                                                            .child("★"),
                                                                    )
                                                                })
                                                                .when(missing_id, |r| {
                                                                    r.child(theme::pill(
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
                                                                .child(format!(
                                                                    "{}  ·  {auth_tag}",
                                                                    h.label()
                                                                )),
                                                        ),
                                                )
                                                .when(
                                                    !h.group.is_empty() || !h.tags.is_empty(),
                                                    |row| row.child(tags),
                                                ),
                                        )
                                        .on_click(cx.listener(move |ui, _, w, cx| {
                                            ui.select_host(id, w, cx)
                                        })),
                                )
                            })
                            .collect()
                    }),
                )
                .track_scroll(book.scroll.clone())
                .size_full(),
            ),
        )
    }
}
