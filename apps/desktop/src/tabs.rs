use super::*;

pub const HEIGHT: f32 = 44.;

#[derive(Clone, Copy)]
pub enum Close {
    Tab(SessionId),
    Window,
}

impl EasyCatty {
    pub fn current(&self) -> Option<&Tab> {
        self.tabs.iter().find(|tab| Some(tab.id) == self.active)
    }

    pub fn live_id(&self) -> Option<SessionId> {
        self.current()
            .filter(|t| t.online && self.closing.is_none())
            .map(|t| t.id)
    }

    fn capacity(w: &Window) -> usize {
        ((f32::from(w.viewport_size().width) - 460.) / 168.).max(1.) as usize
    }

    pub fn reveal_active(&mut self, w: &Window) {
        let count = Self::capacity(w);
        self.tab_offset = self.tab_offset.min(self.tabs.len().saturating_sub(count));
        if let Some(i) = self.tabs.iter().position(|t| Some(t.id) == self.active) {
            if i < self.tab_offset {
                self.tab_offset = i;
            }
            if i >= self.tab_offset + count {
                self.tab_offset = i + 1 - count;
            }
        }
    }

    pub fn switch(&mut self, id: SessionId, cx: &mut Context<Self>) {
        if self.active == Some(id) || !self.tabs.iter().any(|t| t.id == id) {
            return;
        }
        if !self.composition.is_empty() {
            self.error = Some("请先完成或取消当前输入法组词。");
            cx.notify();
            return;
        }
        self.submit(Request::Select(id), "正在切换会话…", cx);
    }

    pub fn request_exit(&mut self, cx: &mut Context<Self>) -> bool {
        if self.tabs.is_empty() && !self.authenticating {
            return true;
        }
        self.proposed = None;
        self.paste = None;
        self.closing = Some(Close::Window);
        cx.notify();
        false
    }

    pub fn tab_bar(&self, w: &Window, cx: &mut Context<Self>) -> Div {
        let cap = Self::capacity(w);
        let start = self.tab_offset.min(self.tabs.len().saturating_sub(cap));
        let in_terminal = matches!(self.page, Page::Terminal(_));
        let on_hub = !in_terminal;
        let mut bar = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap_1()
            .h(px(HEIGHT))
            .bg(rgb(theme::p().chrome))
            .border_b_1()
            .border_color(rgb(theme::p().border_subtle))
            .text_color(rgb(theme::p().text))
            .child(
                div()
                    .w(px(if in_terminal { 142. } else { 224. }))
                    .h_full()
                    .flex_shrink_0()
                    .px_4()
                    .border_r_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .window_control_area(WindowControlArea::Drag)
                    .child(
                        div()
                            .w(px(24.))
                            .h(px(24.))
                            .rounded_md()
                            .bg(rgba(theme::p().accent_bg))
                            .border_1()
                            .border_color(rgba(theme::p().accent_border))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icons::icon("terminal", 14., theme::p().accent_text)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::p().text))
                            .child("EasyCatty"),
                    ),
            )
            .child(
                div()
                    .id("hub-tab")
                    .ml_2()
                    .h(px(30.))
                    .px_3()
                    .rounded_md()
                    .border_1()
                    .border_color(if on_hub {
                        rgb(theme::p().border)
                    } else {
                        rgb(theme::p().chrome)
                    })
                    .bg(rgb(if on_hub {
                        theme::p().surface
                    } else {
                        theme::p().chrome
                    }))
                    .hover(|s| s.bg(rgb(theme::p().elevated)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icons::icon(
                        "home",
                        13.,
                        if on_hub {
                            theme::p().accent_text
                        } else {
                            theme::p().text_muted
                        },
                    ))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(if on_hub {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(rgb(if on_hub {
                                theme::p().text
                            } else {
                                theme::p().text_muted
                            }))
                            .child("工作台"),
                    )
                    .on_click(cx.listener(|ui, _, _, cx| {
                        if !ui.composition.is_empty() {
                            return;
                        }
                        if matches!(ui.page, Page::Terminal(_)) {
                            ui.drawer = None;
                            ui.submit(Request::New, "正在返回工作台…", cx);
                        } else {
                            ui.queue_visible = false;
                            ui.page = Page::Form;
                            ui.error = None;
                            cx.notify();
                        }
                    })),
            );
        if start > 0 {
            bar = bar.child(
                Button::new("previous")
                    .xsmall()
                    .ghost()
                    .label("‹")
                    .on_click(cx.listener(move |ui, _, _, cx| {
                        ui.tab_offset = start.saturating_sub(cap);
                        cx.notify();
                    })),
            );
        }
        for tab in self.tabs.iter().skip(start).take(cap) {
            let id = tab.id;
            let title = tab.label();
            let selected = self.active == Some(id);
            bar = bar.child(
                div()
                    .w(px(164.))
                    .h(px(30.))
                    .rounded_md()
                    .border_1()
                    .border_color(if selected {
                        rgb(theme::p().border)
                    } else {
                        rgb(theme::p().chrome)
                    })
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .bg(rgb(if selected {
                        theme::p().surface
                    } else {
                        theme::p().chrome
                    }))
                    .hover(|s| s.bg(rgb(theme::p().elevated)))
                    .child(
                        div()
                            .id(("session", id as usize))
                            .debug_selector(|| format!("tab-{id}"))
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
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
                                    .font_weight(if selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(rgb(if !tab.online {
                                        theme::p().danger
                                    } else if selected {
                                        theme::p().text
                                    } else {
                                        theme::p().text_muted
                                    }))
                                    .child(format!("{id} · {title}")),
                            )
                            .on_click(cx.listener(move |ui, _, _, cx| ui.switch(id, cx))),
                    )
                    .child(
                        div()
                            .id(("close", id as usize))
                            .w(px(18.))
                            .h(px(18.))
                            .rounded_sm()
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(rgba(theme::p().danger_bg)))
                            .child(icons::icon("win-close", 11., theme::p().text_dim))
                            .on_click(cx.listener(move |ui, _, _, cx| {
                                ui.closing = Some(Close::Tab(id));
                                cx.notify();
                            })),
                    ),
            );
        }
        if start + cap < self.tabs.len() {
            bar = bar.child(
                Button::new("next")
                    .xsmall()
                    .ghost()
                    .label("›")
                    .on_click(cx.listener(move |ui, _, _, cx| {
                        ui.tab_offset = (start + cap).min(ui.tabs.len().saturating_sub(cap));
                        cx.notify();
                    })),
            );
        }
        bar = bar.child(
            div()
                .id("new-tab")
                .debug_selector(|| "new-tab".into())
                .w(px(28.))
                .h(px(28.))
                .ml_1()
                .rounded_md()
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(rgb(theme::p().elevated)))
                .child(icons::icon("plus", 14., theme::p().text_muted))
                .on_click(cx.listener(|ui, _, w, cx| {
                    if !ui.composition.is_empty() {
                        return;
                    }
                    if matches!(ui.page, Page::Terminal(_)) {
                        ui.select_host(0, w, cx);
                        ui.drawer = Some(Drawer::QuickConnect);
                        ui.submit(Request::New, "正在打开快速连接…", cx);
                    } else {
                        ui.open_quick_connect(w, cx);
                    }
                })),
        );
        bar = bar.child(
            div()
                .id("new-local-tab")
                .w(px(28.))
                .h(px(28.))
                .rounded_md()
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(rgb(theme::p().elevated)))
                .child(icons::icon("terminal", 14., theme::p().text_muted))
                .on_click(cx.listener(|ui, _, _, cx| ui.open_local_terminal(cx))),
        );
        let maximized = w.is_maximized();
        bar.child(
            div()
                .flex_1()
                .h_full()
                .window_control_area(WindowControlArea::Drag),
        )
        .child(
            div()
                .id("toggle-theme")
                .w(px(30.))
                .h(px(28.))
                .mr_1()
                .rounded_md()
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(rgb(theme::p().elevated)))
                .child(icons::icon(
                    if theme::is_light() { "moon" } else { "sun" },
                    14.,
                    theme::p().text_muted,
                ))
                .on_click(cx.listener(|_, _, _, cx| {
                    theme::toggle(cx);
                    cx.notify();
                })),
        )
        .when(!self.tabs.is_empty(), |bar| {
            bar.child(
                div().pr_1().child(
                    Button::new("exit")
                        .debug_selector(|| "exit".into())
                        .xsmall()
                        .ghost()
                        .label("退出")
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.request_exit(cx);
                        })),
                ),
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .h_full()
                .flex_shrink_0()
                .when(cfg!(unix), |controls| controls.hidden())
                .child(
                    div()
                        .id("win-min")
                        .w(px(46.))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .window_control_area(WindowControlArea::Min)
                        .hover(|s| s.bg(rgb(theme::p().elevated)))
                        .child(icons::icon("win-min", 13., theme::p().text_muted)),
                )
                .child(
                    div()
                        .id("win-max")
                        .w(px(46.))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .window_control_area(WindowControlArea::Max)
                        .hover(|s| s.bg(rgb(theme::p().elevated)))
                        .child(icons::icon(
                            if maximized { "win-restore" } else { "win-max" },
                            13.,
                            theme::p().text_muted,
                        )),
                )
                .child(
                    div()
                        .id("win-close")
                        .w(px(46.))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .window_control_area(WindowControlArea::Close)
                        .hover(|s| s.bg(rgb(0xdc2626)))
                        .child(icons::icon("win-close", 13., theme::p().text_muted)),
                ),
        )
    }

    pub fn exit_panel(&self, action: Close, cx: &mut Context<Self>) -> Div {
        let mut panel = theme::card_chrome(500.);
        match action {
            Close::Tab(id) => {
                let target = self
                    .tabs
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| {
                        if let Some(c) = &t.connection {
                            format!("{} @ {} : {}", c.target.user, c.target.host, c.target.port)
                        } else if t.local {
                            (if cfg!(windows) {
                                "本地终端 · PowerShell"
                            } else {
                                "本地终端"
                            })
                            .into()
                        } else {
                            "离线演示".into()
                        }
                    })
                    .unwrap_or_else(|| "离线演示".into());
                let busy = self
                    .jobs
                    .iter()
                    .any(|t| t.session == id && t.state.active());
                panel = panel
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("结束标签 {id}")),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(rgb(theme::p().canvas))
                            .border_1()
                            .border_color(rgb(theme::p().border_subtle))
                            .font_family(crate::theme::MONO)
                            .text_xs()
                            .text_color(rgb(theme::p().text_muted))
                            .child(target),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(theme::p().text_muted))
                            .child(if busy {
                                "该标签有传输任务，请先等待完成或在队列中取消。"
                            } else {
                                "将关闭该会话，其余标签不受影响。"
                            }),
                    )
                    .when(!busy, |panel| {
                        panel.child(
                            Button::new("end-session")
                                .debug_selector(|| "end-session".into())
                                .small()
                                .danger()
                                .label("结束此会话")
                                .on_click(cx.listener(move |ui, _, _, cx| {
                                    ui.closing = None;
                                    ui.submit(Request::Close(id), "正在结束此会话…", cx);
                                })),
                        )
                    });
            }
            Close::Window => {
                let jobs = self.jobs.iter().filter(|t| t.state.active()).count();
                let count = self.tabs.iter().filter(|t| t.online).count();
                let tunnels = self.tunnels.len();
                panel = panel
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("关闭窗口"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(theme::pill(
                                format!("{count} 个在线会话"),
                                theme::p().accent_text,
                                theme::p().accent_bg,
                            ))
                            .child(theme::pill(
                                format!("{jobs} 个活动传输"),
                                theme::p().info,
                                theme::p().info_bg,
                            ))
                            .when(tunnels > 0, |row| {
                                row.child(theme::pill(
                                    format!("{tunnels} 条端口转发"),
                                    theme::p().success_text,
                                    theme::p().success_bg,
                                ))
                            }),
                    )
                    .child(div().text_sm().text_color(rgb(theme::p().text_muted)).child(
                        "保留时会话、传输与端口转发将在后台继续；全部退出将断开所有连接并停止隧道。",
                    ))
                    .child(
                        Button::new("detach")
                            .debug_selector(|| "detach".into())
                            .small()
                            .primary()
                            .label(if cfg!(windows) { "保留会话并关闭窗口" } else { "保留会话并最小化" })
                            .on_click(cx.listener(|ui, _, w, cx| {
                                if cfg!(windows) {
                                    w.remove_window();
                                } else {
                                    ui.closing = None;
                                    w.minimize_window();
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("end-all")
                            .debug_selector(|| "end-all".into())
                            .small()
                            .danger()
                            .label("全部断开并退出")
                            .on_click(cx.listener(|ui, _, _, cx| {
                                ui.closing = None;
                                ui.submit(Request::End, "正在断开所有会话…", cx);
                            })),
                    );
            }
        }
        panel = panel.child(
            Button::new("dismiss")
                .small()
                .ghost()
                .label("取消")
                .on_click(cx.listener(|ui, _, w, cx| {
                    ui.closing = None;
                    if matches!(ui.page, Page::Terminal(_)) {
                        ui.focus.focus(w);
                    }
                    cx.notify();
                })),
        );
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(theme::p().canvas))
            .text_color(rgb(theme::p().text))
            .child(panel)
    }
}
