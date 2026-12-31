use super::*;
use protocol::tunnels::{Mode, Rule};

fn format_bytes(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else if n < 1024 * 1024 * 1024 {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", n as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

impl EasyCatty {
    pub(crate) fn open_tunnels(&mut self, cx: &mut Context<Self>) {
        self.queue_visible = false;
        self.tunnels_visible = false;
        self.drawer = None;
        self.error = self.book.refresh().err();
        self.tunnel_error = None;
        self.sync_tunnel_session();
        self.page = Page::Tunnels;
        cx.notify();
    }

    pub(crate) fn sync_tunnel_session(&mut self) {
        let ssh_tabs: Vec<SessionId> = self
            .tabs
            .iter()
            .filter(|t| t.online && t.connection.is_some())
            .map(|t| t.id)
            .collect();
        if let Some(current) = self.book.tunnel_session
            && ssh_tabs.contains(&current)
        {
            return;
        }
        self.book.tunnel_session = self
            .active
            .filter(|id| ssh_tabs.contains(id))
            .or_else(|| ssh_tabs.first().copied());
    }

    pub(crate) fn select_tunnel_rule(&mut self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        self.book.editing_tunnel = id;
        let found = self.book.tunnel_rules.iter().find(|r| r.id == id).cloned();
        if let Some(saved) = found {
            self.book.tunnel_mode = saved.rule.mode;
            self.book
                .tunnel_name
                .update(cx, |s, cx| s.set_value(saved.name, w, cx));
            self.book
                .tunnel_bind_host
                .update(cx, |s, cx| s.set_value(saved.rule.bind_host, w, cx));
            self.book.tunnel_bind_port.update(cx, |s, cx| {
                s.set_value(saved.rule.bind_port.to_string(), w, cx)
            });
            self.book
                .tunnel_target_host
                .update(cx, |s, cx| s.set_value(saved.rule.target_host, w, cx));
            self.book.tunnel_target_port.update(cx, |s, cx| {
                s.set_value(
                    if saved.rule.target_port == 0 {
                        String::new()
                    } else {
                        saved.rule.target_port.to_string()
                    },
                    w,
                    cx,
                )
            });
        } else {
            self.book.tunnel_mode = Mode::Local;
            self.book
                .tunnel_name
                .update(cx, |s, cx| s.set_value("", w, cx));
            self.book
                .tunnel_bind_host
                .update(cx, |s, cx| s.set_value("127.0.0.1", w, cx));
            self.book
                .tunnel_bind_port
                .update(cx, |s, cx| s.set_value("", w, cx));
            self.book
                .tunnel_target_host
                .update(cx, |s, cx| s.set_value("127.0.0.1", w, cx));
            self.book
                .tunnel_target_port
                .update(cx, |s, cx| s.set_value("", w, cx));
        }
        self.error = None;
        self.tunnel_error = None;
        cx.notify();
    }

    fn tunnel_rule_from_form(&self, cx: &App) -> Rule {
        let bind_host = self
            .book
            .tunnel_bind_host
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let bind_port = self
            .book
            .tunnel_bind_port
            .read(cx)
            .value()
            .trim()
            .parse::<u16>()
            .unwrap_or(0);
        let target_host = self
            .book
            .tunnel_target_host
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let target_port = self
            .book
            .tunnel_target_port
            .read(cx)
            .value()
            .trim()
            .parse::<u16>()
            .unwrap_or(0);
        Rule {
            mode: self.book.tunnel_mode,
            bind_host: if bind_host.is_empty() {
                "127.0.0.1".into()
            } else {
                bind_host
            },
            bind_port,
            target_host,
            target_port,
        }
    }

    pub(crate) fn save_tunnel_rule(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let name = self.book.tunnel_name.read(cx).value().to_string();
        let rule = self.tunnel_rule_from_form(cx);
        let id = self.book.editing_tunnel;
        match self
            .book
            .library()
            .and_then(|db| db.save_tunnel_rule(id, &name, &rule))
            .and_then(|saved_id| {
                self.book.refresh()?;
                Ok(saved_id)
            }) {
            Ok(saved_id) => self.select_tunnel_rule(saved_id, w, cx),
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }

    pub(crate) fn delete_tunnel_rule(&mut self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        match self
            .book
            .library()
            .and_then(|db| db.remove_tunnel_rule(id))
            .and_then(|()| self.book.refresh())
        {
            Ok(()) => {
                if self.book.editing_tunnel == id {
                    self.select_tunnel_rule(0, w, cx);
                } else {
                    self.error = None;
                    cx.notify();
                }
            }
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }

    pub(crate) fn start_tunnel_rule(&mut self, rule: Rule, cx: &mut Context<Self>) {
        if let Err(e) = rule.validate() {
            self.error = Some(e);
            cx.notify();
            return;
        }
        self.sync_tunnel_session();
        let Some(session_id) = self.book.tunnel_session else {
            self.error = Some("请先建立一个在线 SSH 会话，再启动端口转发。");
            cx.notify();
            return;
        };
        self.error = None;
        self.tunnel_error = None;
        if self
            .requests
            .try_send(Request::StartTunnel(session_id, rule))
            .is_err()
        {
            self.error = Some("会话进程暂不可用，请重试。");
        }
        cx.notify();
    }

    pub(crate) fn stop_tunnel(&mut self, id: u64, cx: &mut Context<Self>) {
        self.tunnel_error = None;
        if self.requests.try_send(Request::StopTunnel(id)).is_err() {
            self.error = Some("会话进程暂不可用，请重试。");
        }
        cx.notify();
    }

    pub(crate) fn tunnels_panel(&self, cx: &mut Context<Self>) -> Div {
        let ssh_tabs: Vec<&Tab> = self
            .tabs
            .iter()
            .filter(|t| t.online && t.connection.is_some())
            .collect();
        let editing = self.book.editing_tunnel;
        let mode = self.book.tunnel_mode;

        // Active tunnels list
        let mut active_list = div().flex().flex_col().gap_2();
        if self.tunnels.is_empty() {
            active_list = active_list.child(
                div()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(theme::p().surface))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::p().text))
                            .child("当前无运行中的端口转发"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::p().text_muted))
                            .child("所有隧道由后台 session-host 托管；即使关闭主窗口，端口转发也会继续运行。"),
                    ),
            );
        } else {
            for t in &self.tunnels {
                let id = t.id;
                let (badge_fg, badge_bg) = match t.rule.mode {
                    Mode::Local => (theme::p().accent_text, theme::p().accent_bg),
                    Mode::Remote => (theme::p().warn, theme::p().warn_bg),
                    Mode::Dynamic => (theme::p().success_text, theme::p().success_bg),
                };
                active_list = active_list.child(
                    div()
                        .p_3()
                        .rounded_xl()
                        .bg(rgb(theme::p().surface))
                        .border_1()
                        .border_color(rgb(theme::p().border_subtle))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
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
                                        .child(theme::dot(theme::p().success))
                                        .child(theme::pill(t.rule.mode.flag(), badge_fg, badge_bg))
                                        .child(
                                            div()
                                                .truncate()
                                                .font_family(crate::theme::MONO)
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(theme::p().text))
                                                .child(t.rule.summary()),
                                        ),
                                )
                                .child(
                                    div()
                                        .font_family(crate::theme::MONO)
                                        .text_xs()
                                        .text_color(rgb(theme::p().text_muted))
                                        .child(format!(
                                            "会话 #{} ({}) · 活动连接 {} / 累计 {} · ↑ {} ↓ {}",
                                            t.session,
                                            t.host_label,
                                            t.active_conns,
                                            t.total_conns,
                                            format_bytes(t.bytes_out),
                                            format_bytes(t.bytes_in)
                                        )),
                                ),
                        )
                        .child(
                            Button::new(("stop-tunnel", id as usize))
                                .xsmall()
                                .danger()
                                .label("停止")
                                .on_click(cx.listener(move |ui, _, _, cx| ui.stop_tunnel(id, cx))),
                        ),
                );
            }
        }

        // Saved rules list
        let mut saved_list = div().flex().flex_col().gap_2();
        if self.book.tunnel_rules.is_empty() {
            saved_list = saved_list.child(
                div()
                    .p_4()
                    .rounded_xl()
                    .bg(rgb(theme::p().surface))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .text_xs()
                    .text_color(rgb(theme::p().text_muted))
                    .child("暂无已保存的转发规则。可在右侧新建规则并保存，之后一键启动。"),
            );
        } else {
            for item in &self.book.tunnel_rules {
                let id = item.id;
                let selected = editing == id;
                let rule = item.rule.clone();
                saved_list = saved_list.child(
                    div()
                        .id(("saved-tunnel", id as usize))
                        .p_3()
                        .rounded_xl()
                        .bg(rgb(if selected {
                            theme::p().selected
                        } else {
                            theme::p().surface
                        }))
                        .border_1()
                        .border_color(rgb(if selected {
                            theme::p().accent
                        } else {
                            theme::p().border_subtle
                        }))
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
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(theme::chip(
                                            item.rule.mode.flag(),
                                            theme::p().accent_text,
                                        ))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_sm()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgb(theme::p().text))
                                                .child(item.name.clone()),
                                        ),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .font_family(crate::theme::MONO)
                                        .text_xs()
                                        .text_color(rgb(theme::p().text_muted))
                                        .child(item.rule.summary()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .flex_shrink_0()
                                .child(
                                    Button::new(("start-saved-tunnel", id as usize))
                                        .xsmall()
                                        .primary()
                                        .label("启动")
                                        .on_click(cx.listener(move |ui, _, _, cx| {
                                            cx.stop_propagation();
                                            ui.start_tunnel_rule(rule.clone(), cx);
                                        })),
                                )
                                .child(
                                    Button::new(("del-saved-tunnel", id as usize))
                                        .xsmall()
                                        .ghost()
                                        .label("删除")
                                        .on_click(cx.listener(move |ui, _, w, cx| {
                                            cx.stop_propagation();
                                            ui.delete_tunnel_rule(id, w, cx);
                                        })),
                                ),
                        )
                        .on_click(
                            cx.listener(move |ui, _, w, cx| ui.select_tunnel_rule(id, w, cx)),
                        ),
                );
            }
        }

        let mode_btn = |id: &'static str, m: Mode, label: &'static str| {
            let active = mode == m;
            div()
                .id(id)
                .flex_1()
                .h(px(28.))
                .rounded_md()
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .font_weight(if active {
                    FontWeight::SEMIBOLD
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
                    theme::p().canvas
                }))
                .child(label)
                .on_click(cx.listener(move |ui, _, _, cx| {
                    ui.book.tunnel_mode = m;
                    cx.notify();
                }))
        };

        let session_selector = if ssh_tabs.is_empty() {
            div()
                .px_3()
                .py_2()
                .rounded_lg()
                .bg(rgba(theme::p().warn_bg))
                .text_xs()
                .text_color(rgb(theme::p().warn))
                .child("当前无在线 SSH 会话。可先保存规则，连接 SSH 后一键启动。")
        } else {
            let mut row = div().flex().flex_wrap().gap_1();
            for tab in ssh_tabs {
                let tid = tab.id;
                let chosen = self.book.tunnel_session == Some(tid);
                row = row.child(
                    div()
                        .id(("pick-tunnel-session", tid as usize))
                        .px_2()
                        .py(px(4.))
                        .rounded_md()
                        .cursor_pointer()
                        .border_1()
                        .border_color(rgb(if chosen {
                            theme::p().accent
                        } else {
                            theme::p().border_subtle
                        }))
                        .bg(rgb(if chosen {
                            theme::p().selected
                        } else {
                            theme::p().canvas
                        }))
                        .text_xs()
                        .text_color(rgb(theme::p().text))
                        .child(format!("#{tid} {}", tab.label()))
                        .on_click(cx.listener(move |ui, _, _, cx| {
                            ui.book.tunnel_session = Some(tid);
                            cx.notify();
                        })),
                );
            }
            row
        };

        let editor = theme::section_card()
            .w(px(372.))
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(theme::section_label(if editing == 0 {
                        "新建端口转发"
                    } else {
                        "编辑转发规则"
                    }))
                    .when(editing != 0, |r| {
                        r.child(
                            Button::new("new-tunnel-rule")
                                .xsmall()
                                .ghost()
                                .label("新建")
                                .on_click(cx.listener(|ui, _, w, cx| {
                                    ui.select_tunnel_rule(0, w, cx);
                                })),
                        )
                    }),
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
                            .child("绑定在线 SSH 会话"),
                    )
                    .child(session_selector),
            )
            .child(
                div()
                    .p(px(3.))
                    .rounded_lg()
                    .bg(rgb(theme::p().canvas))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .gap_1()
                    .child(mode_btn("mode-local", Mode::Local, "本地 -L"))
                    .child(mode_btn("mode-remote", Mode::Remote, "远程 -R"))
                    .child(mode_btn("mode-dynamic", Mode::Dynamic, "SOCKS5 -D")),
            )
            .child(field("规则名称", &self.book.tunnel_name, 0))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        field(
                            if mode == Mode::Remote {
                                "远端监听地址"
                            } else {
                                "本地监听地址"
                            },
                            &self.book.tunnel_bind_host,
                            1,
                        )
                        .flex_1(),
                    )
                    .child(field("端口", &self.book.tunnel_bind_port, 2).w(px(90.))),
            )
            .when(mode != Mode::Dynamic, |card| {
                card.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            field(
                                if mode == Mode::Remote {
                                    "本机目标地址"
                                } else {
                                    "远端目标地址"
                                },
                                &self.book.tunnel_target_host,
                                3,
                            )
                            .flex_1(),
                        )
                        .child(field("目标端口", &self.book.tunnel_target_port, 4).w(px(90.))),
                )
            })
            .when_some(self.tunnel_error.as_ref(), |card, err| {
                card.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .bg(rgba(theme::p().danger_bg))
                        .border_1()
                        .border_color(rgba(theme::p().danger_border))
                        .text_xs()
                        .text_color(rgb(theme::p().danger))
                        .child(err.clone()),
                )
            })
            .child(
                div()
                    .pt_2()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("save-tunnel-rule")
                            .small()
                            .label("保存规则")
                            .on_click(cx.listener(|ui, _, w, cx| ui.save_tunnel_rule(w, cx))),
                    )
                    .child(
                        Button::new("start-tunnel-now")
                            .small()
                            .primary()
                            .label("立即启动")
                            .on_click(cx.listener(|ui, _, _, cx| {
                                let rule = ui.tunnel_rule_from_form(cx);
                                ui.start_tunnel_rule(rule, cx);
                            })),
                    ),
            );

        let left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(theme::section_label("运行中隧道 · 后台托管"))
                            .child(theme::pill(
                                format!("{} 条运行中", self.tunnels.len()),
                                theme::p().success_text,
                                theme::p().success_bg,
                            )),
                    )
                    .child(active_list),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(theme::section_label("已保存转发规则"))
                    .child(saved_list),
            );

        div().flex().items_start().gap_5().child(left).child(editor)
    }

    pub(crate) fn terminal_tunnels_overlay(&self, cx: &mut Context<Self>) -> Div {
        div()
            .size_full()
            .bg(rgb(theme::p().canvas))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(52.))
                    .flex_shrink_0()
                    .px_6()
                    .border_b_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::p().text))
                            .child("端口转发（后台托管）"),
                    )
                    .child(
                        Button::new("close-tunnels-overlay")
                            .small()
                            .label("返回终端")
                            .on_click(cx.listener(|ui, _, w, cx| {
                                ui.tunnels_visible = false;
                                ui.focus.focus(w);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id("terminal-tunnels-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_6()
                    .child(div().max_w(px(1080.)).child(self.tunnels_panel(cx))),
            )
    }
}
