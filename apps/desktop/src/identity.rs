use super::*;
use crate::vault;
use protocol::Credential;

impl Book {
    fn current_identity(&self) -> Option<&Identity> {
        self.identities.iter().find(|i| Some(i.id) == self.identity)
    }
    pub fn check_identity(&self, t: &Target) -> library::Result<()> {
        if let Some(id) = self.identity {
            let list = self.library()?.identities()?;
            let identity = list
                .iter()
                .find(|i| i.id == id)
                .ok_or("身份缺失，请重新选择并保存主机。")?;
            if identity.user != t.user {
                return Err("用户名与身份不匹配，请重新选择身份。");
            }
        }
        Ok(())
    }
    pub fn secret_label(&self) -> &'static str {
        if self
            .current_identity()
            .is_some_and(|i| !i.key_path.is_empty())
        {
            "私钥口令"
        } else {
            "登录密码"
        }
    }
    pub fn pin_change(&self, t: &Target) -> Option<Target> {
        self.selected()
            .map(|h| &h.target)
            .filter(|old| {
                old.host == t.host && old.port == t.port && old.pin != t.pin && t.validate().is_ok()
            })
            .cloned()
    }
}

impl EasyCatty {
    fn bind(&mut self, id: Option<i64>, w: &mut Window, cx: &mut Context<Self>) {
        self.book.identity = id;
        if let Some(i) = self.book.current_identity() {
            self.user
                .update(cx, |s, cx| s.set_value(i.user.clone(), w, cx));
        }
        self.book.removing = None;
        self.error = None;
        self.page = Page::Form;
        cx.notify();
    }

    pub fn identity_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (label, color) = match (self.book.identity, self.book.current_identity()) {
            (_, Some(i)) => (
                format!("{} · {}", i.name, self.book.secret_label()),
                theme::p().text,
            ),
            (Some(_), _) => ("身份缺失 · 点击重新绑定".to_string(), theme::p().danger),
            _ => ("选择或新建身份".to_string(), theme::p().text_muted),
        };
        div()
            .id("manage-identities")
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
                    .child(icons::icon("key", 14., theme::p().text_muted))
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
            }))
    }

    pub fn identity_panel(&self, cx: &mut Context<Self>) -> Div {
        let b = &self.book;
        if let Some(id) = b.removing {
            let mut affected = Vec::new();
            let mut card = theme::section_card()
                .max_w(px(560.))
                .bg(rgb(theme::p().surface))
                .child(theme::section_label("删除身份确认"))
                .child(theme::alert(
                    "确认删除此身份？关联主机保留，已记住的凭据会清除。",
                ));
            for h in b.rows.iter().filter(|h| h.identity == Some(id)) {
                affected.push(h.id);
                card = card.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .bg(rgb(theme::p().canvas))
                        .border_1()
                        .border_color(rgb(theme::p().border_subtle))
                        .text_xs()
                        .text_color(rgb(theme::p().text_muted))
                        .child(format!("{} · {}", h.name, h.label())),
                );
            }
            affected.sort_unstable();
            return card.child(
                div()
                    .pt_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("confirm")
                            .small()
                            .danger()
                            .label(format!("删除身份，影响 {} 台主机", affected.len()))
                            .on_click(cx.listener(move |ui, _, _, cx| {
                                ui.error = ui
                                    .book
                                    .library()
                                    .and_then(|db| db.remove_identity(id, &affected))
                                    .and_then(|_| ui.book.refresh())
                                    .err();
                                ui.book.removing = None;
                                cx.notify();
                            })),
                    )
                    .child(Button::new("abort").small().ghost().label("取消").on_click(
                        cx.listener(|ui, _, _, cx| {
                            ui.book.removing = None;
                            cx.notify();
                        }),
                    )),
            );
        }
        let mut list = theme::section_card()
            .flex_1()
            .min_w_0()
            .bg(rgb(theme::p().surface))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(theme::section_label("已保存身份"))
                            .child(theme::pill(
                                format!("{}", b.identities.len()),
                                theme::p().text_muted,
                                theme::p().accent_bg,
                            )),
                    )
                    .child(
                        Button::new("unlink")
                            .xsmall()
                            .ghost()
                            .label("不绑定 · 手动密码")
                            .on_click(cx.listener(|ui, _, w, cx| ui.bind(None, w, cx))),
                    ),
            );
        if b.identities.is_empty() {
            list = list.child(
                div()
                    .py_6()
                    .text_xs()
                    .text_color(rgb(theme::p().text_dim))
                    .text_center()
                    .child("尚未保存身份，可在右侧新建用户名或加密 OpenSSH 私钥配置。"),
            );
        } else {
            for i in &b.identities {
                let id = i.id;
                let used = b.rows.iter().filter(|h| h.identity == Some(id)).count();
                let (kind, k_fg, k_bg) = if i.key_path.is_empty() {
                    ("密码", theme::p().info, theme::p().info_bg)
                } else {
                    ("加密私钥", theme::p().accent_text, theme::p().accent_bg)
                };
                list = list.child(
                    div()
                        .flex()
                        .gap_3()
                        .items_center()
                        .px_3()
                        .py(px(10.))
                        .rounded_lg()
                        .bg(rgb(theme::p().canvas))
                        .border_1()
                        .border_color(rgb(theme::p().border_subtle))
                        .child(icons::icon("key", 15., k_fg))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .truncate()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(theme::p().text))
                                        .child(i.name.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .font_family(crate::theme::MONO)
                                        .text_xs()
                                        .text_color(rgb(theme::p().text_muted))
                                        .child(format!("{}  ·  关联 {} 台主机", i.user, used)),
                                ),
                        )
                        .child(theme::pill(kind, k_fg, k_bg))
                        .child(
                            Button::new(("bind", id as usize))
                                .xsmall()
                                .label("选择")
                                .on_click(
                                    cx.listener(move |ui, _, w, cx| ui.bind(Some(id), w, cx)),
                                ),
                        )
                        .child(
                            Button::new(("remove-id", id as usize))
                                .xsmall()
                                .ghost()
                                .label("删除")
                                .on_click(cx.listener(move |ui, _, _, cx| {
                                    ui.book.removing = Some(id);
                                    cx.notify();
                                })),
                        ),
                );
            }
        }
        let create = theme::section_card()
            .w(px(340.))
            .flex_shrink_0()
            .bg(rgb(theme::p().surface))
            .child(theme::section_label("新建身份"))
            .child(field("新身份名称", &b.identity_name, 0))
            .child(field("身份用户名", &b.identity_user, 1))
            .child(field("加密 OpenSSH 私钥路径（可选）", &b.key_path, 2))
            .child(
                Button::new("create-id")
                    .small()
                    .primary()
                    .w_full()
                    .label("新建并选择")
                    .on_click(cx.listener(|ui, _, w, cx| {
                        let b = &ui.book;
                        let result = b.library().and_then(|db| {
                            db.create_identity(
                                b.identity_name.read(cx).value().trim(),
                                b.identity_user.read(cx).value().trim(),
                                b.key_path.read(cx).value().trim(),
                            )
                        });
                        match result.and_then(|id| {
                            ui.book.refresh()?;
                            Ok(id)
                        }) {
                            Ok(id) => {
                                for input in [&ui.book.identity_name, &ui.book.key_path] {
                                    input.update(cx, |s, cx| s.set_value("", w, cx));
                                }
                                ui.bind(Some(id), w, cx);
                            }
                            Err(e) => {
                                ui.error = Some(e);
                                cx.notify();
                            }
                        }
                    })),
            );
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::p().text_muted))
                            .child("选择后回到主机表单，保存主机才会写入关联。"),
                    )
                    .child(
                        Button::new("back")
                            .small()
                            .label("返回主机")
                            .on_click(cx.listener(|ui, _, _, cx| {
                                ui.page = Page::Form;
                                ui.error = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(div().flex().items_start().gap_4().child(list).child(create))
    }

    pub fn pin_panel(&self, old: &Target, new: &Target, cx: &mut Context<Self>) -> Div {
        let old = old.clone();
        let new = new.clone();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(theme::alert("原主机指纹与输入不同，连接已阻止"))
            .child(
                div()
                    .font_family(crate::theme::MONO)
                    .text_sm()
                    .text_color(rgb(theme::p().text))
                    .child(format!("{} : {}", old.host, old.port)),
            )
            .child(
                div()
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(theme::p().canvas))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .font_family(crate::theme::MONO)
                    .text_xs()
                    .child(
                        div()
                            .text_color(rgb(theme::p().text_muted))
                            .child(format!("原：{}", old.pin)),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme::p().warn))
                            .child(format!("新：{}", new.pin)),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::p().text_muted))
                    .child("请先向管理员独立核实。更新会影响同地址和端口的主机，并清除所记凭据，不会自动登录。"),
            )
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("no-pin")
                            .small()
                            .label("取消")
                            .on_click(cx.listener(|ui, _, _, cx| {
                                ui.page = Page::Form;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("accept-pin")
                            .small()
                            .danger()
                            .label("已独立核实，更新指纹")
                            .on_click(cx.listener(move |ui, _, _, cx| {
                                ui.error = ui
                                    .book
                                    .library()
                                    .and_then(|db| db.replace_pin(&old, &new))
                                    .and_then(|_| ui.book.refresh())
                                    .err();
                                ui.page = Page::Form;
                                cx.notify();
                            })),
                    ),
            )
    }

    fn saved_target(&self, cx: &App) -> Option<&Host> {
        self.book
            .selected()
            .filter(|h| h.target == self.target(cx) && h.identity == self.book.identity)
    }

    pub fn credential_actions(&self, cx: &mut Context<Self>) -> Div {
        let mut row = div().flex().items_center().gap_2();
        if cfg!(unix) {
            return row.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::p().text_dim))
                    .child("凭据仅用于本次登录，不保存到磁盘。"),
            );
        }
        let Some(h) = self.saved_target(cx) else {
            return row.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::p().text_dim))
                    .child("仅本次使用。要记住凭据，请先保存主机。"),
            );
        };
        row = row.child(
            Button::new("remember")
                .xsmall()
                .ghost()
                .label(if self.book.remember {
                    "✓ 登录成功后记住"
                } else {
                    "□ 记住凭据"
                })
                .on_click(cx.listener(|ui, _, _, cx| {
                    ui.book.remember = !ui.book.remember;
                    cx.notify();
                })),
        );
        if h.remembered {
            row = row
                .child(
                    Button::new("use")
                        .xsmall()
                        .label("使用已记凭据")
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.error = ui.authenticate(true, cx).err();
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("forget")
                        .xsmall()
                        .ghost()
                        .label("忘记")
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.error = ui
                                .book
                                .library()
                                .and_then(|db| {
                                    db.store_secret(
                                        ui.saved_target(cx).ok_or("请重新选择主机。")?,
                                        None,
                                    )
                                })
                                .and_then(|_| ui.book.refresh())
                                .err();
                            ui.book.remember = false;
                            cx.notify();
                        })),
                );
        }
        row
    }

    pub fn authenticate(&mut self, saved: bool, cx: &mut Context<Self>) -> library::Result<()> {
        let Page::Password(field) = &self.page else {
            return Err("请先核实主机指纹。");
        };
        let db = self.book.library()?;
        let target = self.target(cx);
        self.book.check_identity(&target)?;
        db.check_pin(&target)?;
        let host = self.saved_target(cx);
        let value = if saved {
            let h = host.ok_or("请重新选择主机。")?;
            vault::open(h, &db.secret(h)?)?
        } else {
            field.read(cx).value().to_string()
        };
        if value.is_empty() {
            return Err("请输入密码或私钥口令。");
        }
        self.book.pending = if !saved && self.book.remember {
            Some(vault::seal(host.ok_or("请先保存主机。")?, &value)?)
        } else {
            None
        };
        let credential = match self.book.current_identity() {
            Some(i) if !i.key_path.is_empty() => Credential::EncryptedKey {
                path: i.key_path.clone(),
                passphrase: value,
            },
            _ => Credential::Password(value),
        };
        self.submit(Request::Authenticate(credential), "正在登录…", cx);
        Ok(())
    }
}
