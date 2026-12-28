use super::*;

pub const HEIGHT: f32 = 40.;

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
        ((f32::from(w.viewport_size().width) - 420.) / 168.).max(1.) as usize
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
        let mut bar = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap_1()
            .pl_3()
            .h(px(HEIGHT))
            .bg(rgb(theme::CHROME))
            .border_b_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .text_color(rgb(theme::TEXT))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pr_3()
                    .window_control_area(WindowControlArea::Drag)
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded_md()
                            .bg(rgba(theme::ACCENT_BG))
                            .border_1()
                            .border_color(rgba(theme::ACCENT_BORDER))
                            .font_family("Consolas")
                            .font_weight(FontWeight::BOLD)
                            .text_xs()
                            .text_color(rgb(theme::ACCENT_TEXT))
                            .child(">_"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT))
                            .child("EasyCatty"),
                    ),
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
            let title = tab
                .connection
                .as_ref()
                .map_or("离线演示", |c| c.target.host.as_str());
            let selected = self.active == Some(id);
            bar = bar.child(
                div()
                    .w(px(164.))
                    .h(px(30.))
                    .rounded_md()
                    .border_1()
                    .border_color(if selected {
                        rgb(theme::BORDER)
                    } else {
                        rgb(theme::CHROME)
                    })
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .bg(rgb(if selected {
                        theme::SURFACE
                    } else {
                        theme::CHROME
                    }))
                    .hover(|s| s.bg(rgb(theme::ELEVATED)))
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
                                theme::ACCENT
                            } else {
                                theme::DANGER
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
                                        theme::DANGER
                                    } else if selected {
                                        theme::TEXT
                                    } else {
                                        theme::TEXT_MUTED
                                    }))
                                    .child(format!("{id} · {title}")),
                            )
                            .on_click(cx.listener(move |ui, _, _, cx| ui.switch(id, cx))),
                    )
                    .child(
                        div()
                            .id(("close", id as usize))
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(rgb(theme::TEXT_DIM))
                            .hover(|s| s.bg(rgba(theme::DANGER_BG)).text_color(rgb(theme::DANGER)))
                            .child("×")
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
        if !self.tabs.is_empty() {
            bar = bar.child(
                Button::new("new-tab")
                    .debug_selector(|| "new-tab".into())
                    .xsmall()
                    .ghost()
                    .label("＋ 新建")
                    .on_click(cx.listener(|ui, _, w, cx| {
                        if !ui.composition.is_empty() {
                            return;
                        }
                        ui.select_host(0, w, cx);
                        ui.submit(Request::New, "正在打开主机库…", cx);
                    })),
            );
        }
        let maximized = w.is_maximized();
        bar.child(
            div()
                .flex_1()
                .h_full()
                .window_control_area(WindowControlArea::Drag),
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
                .child(
                    div()
                        .id("win-min")
                        .w(px(44.))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .window_control_area(WindowControlArea::Min)
                        .hover(|s| s.bg(rgb(theme::ELEVATED)))
                        .child(div().w(px(10.)).h(px(1.)).bg(rgb(theme::TEXT_MUTED))),
                )
                .child(
                    div()
                        .id("win-max")
                        .w(px(44.))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .window_control_area(WindowControlArea::Max)
                        .hover(|s| s.bg(rgb(theme::ELEVATED)))
                        .child(if maximized {
                            div()
                                .w(px(9.))
                                .h(px(9.))
                                .border_1()
                                .border_color(rgb(theme::TEXT_MUTED))
                                .rounded(px(1.))
                        } else {
                            div()
                                .w(px(10.))
                                .h(px(10.))
                                .border_1()
                                .border_color(rgb(theme::TEXT_MUTED))
                        }),
                )
                .child(
                    div()
                        .id("win-close")
                        .w(px(46.))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_color(rgb(theme::TEXT_MUTED))
                        .window_control_area(WindowControlArea::Close)
                        .hover(|s| s.bg(rgb(0xdc2626)).text_color(rgb(0xffffff)))
                        .child("×"),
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
                    .and_then(|t| t.connection.as_ref())
                    .map(|c| format!("{} @ {} : {}", c.target.user, c.target.host, c.target.port))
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
                            .bg(rgb(theme::CANVAS))
                            .border_1()
                            .border_color(rgb(theme::BORDER_SUBTLE))
                            .font_family("Consolas")
                            .text_xs()
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(target),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(theme::TEXT_MUTED))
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
                                theme::ACCENT_TEXT,
                                theme::ACCENT_BG,
                            ))
                            .child(theme::pill(
                                format!("{jobs} 个活动传输"),
                                theme::INFO,
                                theme::INFO_BG,
                            )),
                    )
                    .child(div().text_sm().text_color(rgb(theme::TEXT_MUTED)).child(
                        "保留时会话与传输将在后台继续；全部退出将断开所有连接并中断未完成的传输。",
                    ))
                    .child(
                        Button::new("detach")
                            .debug_selector(|| "detach".into())
                            .small()
                            .primary()
                            .label("保留会话并关闭窗口")
                            .on_click(|_, w, _| w.remove_window()),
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
            .bg(rgb(theme::CANVAS))
            .text_color(rgb(theme::TEXT))
            .child(panel)
    }
}
