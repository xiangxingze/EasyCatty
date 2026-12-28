use super::*;

pub const HEIGHT: f32 = 48.;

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
        ((f32::from(w.viewport_size().width) - 230.) / 152.).max(1.) as usize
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
            .px_2()
            .h(px(HEIGHT))
            .bg(rgb(0x0e1825))
            .text_color(rgb(0xdde6f4));
        if start > 0 {
            bar = bar.child(Button::new("previous").label("‹").on_click(cx.listener(
                move |ui, _, _, cx| {
                    ui.tab_offset = start.saturating_sub(cap);
                    cx.notify();
                },
            )));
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
                    .w(px(148.))
                    .h(px(34.))
                    .rounded_md()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .bg(rgb(if selected { 0x26425b } else { 0x152334 }))
                    .child(
                        div()
                            .id(("session", id as usize))
                            .debug_selector(|| format!("tab-{id}"))
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .truncate()
                            .text_sm()
                            .text_color(rgb(if tab.online { 0x9de6d0 } else { 0xffa398 }))
                            .child(format!(
                                "{}{} · {title}",
                                if tab.online { "" } else { "断开 " },
                                id
                            ))
                            .on_click(cx.listener(move |ui, _, _, cx| ui.switch(id, cx))),
                    )
                    .child(
                        div()
                            .id(("close", id as usize))
                            .px_1()
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(0xffa398)))
                            .child("×")
                            .on_click(cx.listener(move |ui, _, _, cx| {
                                ui.closing = Some(Close::Tab(id));
                                cx.notify();
                            })),
                    ),
            );
        }
        if start + cap < self.tabs.len() {
            bar = bar.child(Button::new("next").label("›").on_click(cx.listener(
                move |ui, _, _, cx| {
                    ui.tab_offset = (start + cap).min(ui.tabs.len().saturating_sub(cap));
                    cx.notify();
                },
            )));
        }
        bar.child(
            Button::new("new-tab")
                .debug_selector(|| "new-tab".into())
                .ghost()
                .label("＋ 新建")
                .on_click(cx.listener(|ui, _, w, cx| {
                    if !ui.composition.is_empty() {
                        return;
                    }
                    ui.select_host(0, w, cx);
                    ui.submit(Request::New, "正在打开主机库…", cx);
                })),
        )
        .child(div().flex_1())
        .child(
            Button::new("exit")
                .debug_selector(|| "exit".into())
                .ghost()
                .label("退出")
                .on_click(cx.listener(|ui, _, _, cx| {
                    ui.request_exit(cx);
                })),
        )
    }

    pub fn exit_panel(&self, action: Close, cx: &mut Context<Self>) -> Div {
        let mut panel = div()
            .w(px(490.))
            .p_6()
            .rounded_xl()
            .bg(rgb(0x14202e))
            .flex()
            .flex_col()
            .gap_4();
        match action {
            Close::Tab(id) => {
                let target = self
                    .tabs
                    .iter()
                    .find(|t| t.id == id)
                    .and_then(|t| t.connection.as_ref())
                    .map(|c| format!("{} @ {} : {}", c.target.user, c.target.host, c.target.port))
                    .unwrap_or_else(|| "离线演示".into());
                panel = panel
                    .child(format!("结束标签 {id} · {target}？"))
                    .child(
                        if self
                            .jobs
                            .iter()
                            .any(|t| t.session == id && t.state.active())
                        {
                            "该标签有传输任务，请先等待完成或在队列中取消。"
                        } else {
                            "将关闭该会话，其余标签不受影响。"
                        },
                    )
                    .when(
                        !self
                            .jobs
                            .iter()
                            .any(|t| t.session == id && t.state.active()),
                        |panel| {
                            panel.child(
                                Button::new("end-session")
                                    .debug_selector(|| "end-session".into())
                                    .danger()
                                    .label("结束此会话")
                                    .on_click(cx.listener(move |ui, _, _, cx| {
                                        ui.closing = None;
                                        ui.submit(Request::Close(id), "正在结束此会话…", cx);
                                    })),
                            )
                        },
                    );
            }
            Close::Window => {
                let jobs = self.jobs.iter().filter(|t| t.state.active()).count();
                let count = self.tabs.iter().filter(|t| t.online).count();
                panel = panel
                    .child(format!("当前有 {count} 个运行中的会话、{jobs} 个传输任务"))
                    .child("保留时传输继续。全部退出将断开所有连接并中断未完成的传输。")
                    .child(
                        Button::new("detach")
                            .debug_selector(|| "detach".into())
                            .primary()
                            .label("保留会话并关闭窗口")
                            .on_click(|_, w, _| w.remove_window()),
                    )
                    .child(
                        Button::new("end-all")
                            .debug_selector(|| "end-all".into())
                            .danger()
                            .label("全部断开并退出")
                            .on_click(cx.listener(|ui, _, _, cx| {
                                ui.closing = None;
                                ui.submit(Request::End, "正在断开所有会话…", cx);
                            })),
                    );
            }
        }
        panel = panel.child(Button::new("dismiss").label("取消").on_click(cx.listener(
            |ui, _, w, cx| {
                ui.closing = None;
                if matches!(ui.page, Page::Terminal(_)) {
                    ui.focus.focus(w);
                }
                cx.notify();
            },
        )));
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x0b121d))
            .text_color(rgb(0xe7eff8))
            .child(panel)
    }
}
