use super::*;

pub const HEIGHT: f32 = 44.;

#[derive(Clone, Copy)]
pub enum Close {
    Tab(SessionId),
    Window,
}

#[derive(Clone, Copy)]
pub enum Picker {
    All,
    Host(i64),
    Split(protocol::SplitAxis),
}

// Keep the selection anchored to a stable ID even as the result order changes.
pub fn search_index<T: Copy + PartialEq>(
    ids: &[T],
    picked: Option<T>,
    down: bool,
) -> Option<usize> {
    let last = ids.len().checked_sub(1)?;
    let current = ids.iter().position(|&id| Some(id) == picked);
    Some(match (current, down) {
        (None, true) => 0,
        (None, false) => last,
        (Some(i), true) => (i + 1).min(last),
        (Some(i), false) => i.saturating_sub(1),
    })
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
        ((f32::from(w.viewport_size().width) - 552.) / 160.).max(1.) as usize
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
        if self.editor.as_ref().is_some_and(|e| e.saving) {
            if let Some(ed) = &mut self.editor {
                ed.error = Some("正在保存远程文件，请稍后关闭。");
            }
            cx.notify();
            return false;
        }
        if self.tabs.is_empty() && !self.authenticating {
            return true;
        }
        self.proposed = None;
        self.paste = None;
        self.closing = Some(Close::Window);
        cx.notify();
        false
    }

    pub fn tab_name(&self, t: &Tab) -> String {
        t.connection
            .as_ref()
            .and_then(|c| self.book.profile_for(c))
            .map_or_else(|| t.label().to_owned(), |h| h.name.clone())
    }

    pub fn tab_detail(&self, t: &Tab) -> String {
        let name = self.tab_name(t);
        if let Some(c) = &t.connection {
            let group = self.book.profile_for(c).map_or("", |h| h.group.as_str());
            let prefix = if group.is_empty() {
                String::new()
            } else {
                format!("{group} / ")
            };
            format!(
                "{prefix}{name}   ·   {}@{}:{}",
                c.target.user, c.target.host, c.target.port
            )
        } else {
            name
        }
    }

    pub fn restore_focus(&self, w: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.page, Page::Terminal(_)) && !self.transfer_view {
            if self.ai_visible {
                self.ai.prompt.update(cx, |s, cx| s.focus(w, cx));
            } else if self.find_visible {
                self.search.update(cx, |s, cx| s.focus(w, cx));
            } else {
                self.focus.focus(w);
            }
        } else if self.drawer.is_some() && matches!(self.page, Page::Form) {
            self.host.update(cx, |s, cx| s.focus(w, cx));
        }
    }

    pub fn open_sessions(&mut self, picker: Picker, w: &mut Window, cx: &mut Context<Self>) {
        if !self.composition.is_empty() {
            return;
        }
        self.picker = Some(picker);
        self.picked = None;
        self.picker_scroll.scroll_to_item(0);
        self.session_search.update(cx, |s, cx| {
            s.set_value("", w, cx);
            s.focus(w, cx);
        });
        cx.notify();
    }

    pub fn filtered_sessions(&self, cx: &App) -> Vec<SessionId> {
        let text = self.session_search.read(cx).value().trim().to_lowercase();
        self.tabs
            .iter()
            .filter(|t| {
                let eligible = match self.picker {
                    Some(Picker::Host(id)) => {
                        t.online
                            && t.connection
                                .as_ref()
                                .and_then(|c| self.book.profile_for(c))
                                .is_some_and(|h| h.id == id)
                    }
                    Some(Picker::Split(_)) => t.online && Some(t.id) != self.active,
                    _ => true,
                };
                eligible
                    && format!("#{} {}", t.id, self.tab_detail(t))
                        .to_lowercase()
                        .contains(&text)
            })
            .map(|t| t.id)
            .collect()
    }

    fn dismiss_picker(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self.picked = None;
        self.restore_focus(w, cx);
        cx.notify();
    }

    pub fn choose_session(&mut self, id: SessionId, w: &mut Window, cx: &mut Context<Self>) {
        if !self.filtered_sessions(cx).contains(&id) {
            return;
        }
        let picker = self.picker;
        self.dismiss_picker(w, cx);
        if let Some(Picker::Split(axis)) = picker {
            if let Some(first) = self.live_id() {
                self.set_split(
                    Some(protocol::Split {
                        axis,
                        first,
                        second: id,
                    }),
                    cx,
                );
            }
        } else {
            self.switch(id, cx);
        }
    }

    pub fn session_picker(&self, cx: &mut Context<Self>) -> Div {
        let p = theme::p();
        let ids = self.filtered_sessions(cx);
        let mut list = div()
            .id("session-list")
            .track_scroll(&self.picker_scroll)
            .overflow_y_scroll()
            .max_h(px(300.))
            .flex()
            .flex_col()
            .gap_1();
        if ids.is_empty() {
            list = list.child(
                div()
                    .py_4()
                    .text_color(rgb(p.text_dim))
                    .child("没有匹配的会话"),
            );
        }
        for t in self.tabs.iter().filter(|t| ids.contains(&t.id)) {
            let id = t.id;
            list = list.child(
                div()
                    .id(("picker", id as usize))
                    .flex()
                    .items_center()
                    .h(px(44.))
                    .flex_shrink_0()
                    .gap_3()
                    .px_3()
                    .rounded_md()
                    .when(self.picked == Some(id), |d| d.bg(rgb(p.selected)))
                    .when(self.active == Some(id), |d| {
                        d.child(icons::icon("check", 14., p.accent_text))
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(theme::p().elevated)))
                    .child(theme::dot(if t.online { p.success } else { p.danger }))
                    .child(format!("#{id}"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(self.tab_detail(t)),
                    )
                    .child(div().text_xs().child(if !t.online {
                        "已断开"
                    } else if matches!(self.picker, Some(Picker::Split(_))) {
                        "加入分屏"
                    } else if self.active == Some(id) {
                        "当前会话"
                    } else {
                        "切回"
                    }))
                    .on_click(cx.listener(move |ui, _, w, cx| ui.choose_session(id, w, cx))),
            );
        }
        Self::centered(
            theme::card_chrome(620.)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(match self.picker {
                            Some(Picker::Host(_)) => "选择主机会话",
                            Some(Picker::Split(_)) => "选择另一侧会话",
                            _ => "全部会话",
                        })
                        .child(
                            Button::new("dismiss-picker")
                                .small()
                                .ghost()
                                .label("返回")
                                .on_click(cx.listener(|ui, _, w, cx| {
                                    ui.dismiss_picker(w, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .capture_key_down(cx.listener(|ui, e: &KeyDownEvent, w, cx| {
                            match e.keystroke.key.as_str() {
                                "escape" => ui.dismiss_picker(w, cx),
                                "up" | "down" => {
                                    let ids = ui.filtered_sessions(cx);
                                    if let Some(index) =
                                        search_index(&ids, ui.picked, e.keystroke.key == "down")
                                    {
                                        ui.picked = Some(ids[index]);
                                        ui.picker_scroll.scroll_to_item(index);
                                        cx.notify();
                                    }
                                }
                                _ => return,
                            }
                            cx.stop_propagation();
                        }))
                        .child(Input::new(&self.session_search).cleanable(true)),
                )
                .child(list),
        )
    }

    pub fn tab_bar(&self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = theme::p();
        let cap = Self::capacity(w);
        let mut start = self.tab_offset.min(self.tabs.len().saturating_sub(cap));
        if let Some(i) = self.tabs.iter().position(|t| Some(t.id) == self.active) {
            start = start.clamp((i + 1).saturating_sub(cap), i);
        }
        let terminal = matches!(self.page, Page::Terminal(_));
        let available = (terminal
            || self.auth_overlay()
            || matches!(
                self.page,
                Page::Form | Page::Snippets | Page::Tunnels | Page::ImportSsh | Page::Identities
            ))
            && self.paste.is_none()
            && self.proposed.is_none()
            && self.editor.is_none()
            && !self.tunnels_visible
            && !self.queue_visible
            && self.settings.is_none()
            && self.picker.is_none();
        let count = self.tabs.len().min(cap).max(1) as f32;
        let tab_width =
            ((f32::from(w.viewport_size().width) - 552.) / count - 4.).clamp(132., 180.);
        let tab_style = |selected: bool| {
            div()
                .h(px(38.))
                .mt(px(6.))
                .rounded_t_lg()
                .pb(px(3.))
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .when(selected, |d| d.bg(rgb(p.surface)))
                .when(!selected, |d| {
                    d.text_color(rgb(p.text_muted))
                        .hover(|d| d.bg(rgb(p.sidebar)))
                })
        };
        let mut bar = div()
            .relative()
            .debug_selector(|| "tab-strip".into())
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap_1()
            .h(px(HEIGHT))
            .bg(rgb(p.chrome))
            .text_color(rgb(p.text))
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(1.))
                    .bg(rgb(p.border_subtle)),
            )
            .child(
                div()
                    .pl_3()
                    .pr_2()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag)
                    .flex()
                    .items_center()
                    .child(icons::logo(26.)),
            );
        if available {
            bar = bar
                .child(
                    div()
                        .pr_3()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("EasyCatty"),
                )
                .child(
                    tab_style(!terminal)
                        .id("hub-tab")
                        .px_3()
                        .child(icons::icon(
                            "server",
                            15.,
                            if terminal { p.text_dim } else { p.accent_text },
                        ))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .child("主机库"),
                        )
                        .on_click(cx.listener(|ui, _, _, cx| {
                            if !ui.composition.is_empty() {
                                return;
                            }
                            ui.drawer = None;
                            if matches!(ui.page, Page::Terminal(_)) {
                                ui.submit(Request::New, "返回主机库…", cx);
                            } else {
                                ui.page = Page::Form;
                                ui.error = None;
                                cx.notify();
                            }
                        })),
                );
            for tab in self.tabs.iter().skip(start).take(cap) {
                let id = tab.id;
                let selected = terminal && self.active == Some(id);
                let mut name = self.tab_name(tab);
                if self
                    .tabs
                    .iter()
                    .any(|t| t.id != id && self.tab_name(t) == name)
                {
                    name.push_str(&format!("  ·  {id}"));
                }
                bar = bar.child(
                    tab_style(selected)
                        .id(("session", id as usize))
                        .group("session-tab")
                        .debug_selector(|| format!("tab-{id}"))
                        .w(px(tab_width))
                        .pl_3()
                        .pr_1p5()
                        .child(theme::dot(if tab.online { p.success } else { p.danger }))
                        .child(
                            div()
                                .text_size(px(13.))
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .when(selected, |d| d.font_weight(FontWeight::MEDIUM))
                                .text_color(rgb(if selected { p.text } else { p.text_muted }))
                                .child(name),
                        )
                        .child(
                            div()
                                .id(("close", id as usize))
                                .debug_selector(|| format!("tab-close-{id}"))
                                .when(!selected, |d| {
                                    d.invisible().group_hover("session-tab", |d| d.visible())
                                })
                                .flex_shrink_0()
                                .w(px(22.))
                                .h(px(22.))
                                .rounded_sm()
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|s| s.bg(rgba(theme::p().danger_bg)))
                                .child(icons::icon("win-close", 11., p.text_dim))
                                .on_click(cx.listener(move |ui, _, _, cx| {
                                    cx.stop_propagation();
                                    ui.closing = Some(Close::Tab(id));
                                    cx.notify();
                                })),
                        )
                        .on_click(cx.listener(move |ui, _, _, cx| ui.switch(id, cx))),
                );
            }
            bar = bar
                .when(terminal, |b| {
                    b.child(
                        Button::new("new-tab")
                            .debug_selector(|| "new-tab".into())
                            .ml_1()
                            .text_color(rgb(p.text_muted))
                            .ghost()
                            .icon(icons::glyph("plus"))
                            .tooltip("快速连接 SSH")
                            .on_click(cx.listener(|ui, _, w, cx| {
                                if !ui.composition.is_empty() {
                                    return;
                                }
                                ui.select_host(0, w, cx);
                                ui.drawer = Some(Drawer::QuickConnect);
                                ui.submit(Request::New, "正在打开临时连接…", cx);
                            })),
                    )
                    .child(
                        Button::new("local")
                            .text_color(rgb(p.text_muted))
                            .ghost()
                            .icon(icons::glyph("terminal"))
                            .tooltip(if cfg!(windows) {
                                "打开本机 PowerShell"
                            } else {
                                "打开本地终端"
                            })
                            .on_click(cx.listener(|ui, _, _, cx| ui.open_local_terminal(cx))),
                    )
                })
                .when(!self.tabs.is_empty(), |b| {
                    b.child(
                        Button::new("sessions")
                            .text_color(rgb(p.text_muted))
                            .ghost()
                            .icon(icons::glyph("chevron-down"))
                            .tooltip("搜索所有会话")
                            .on_click(
                                cx.listener(|ui, _, w, cx| ui.open_sessions(Picker::All, w, cx)),
                            ),
                    )
                });
        } else {
            bar = bar
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("EasyCatty"),
                )
                .when_some(self.current(), |bar, t| {
                    bar.child(
                        div()
                            .ml_2()
                            .max_w(px(510.))
                            .truncate()
                            .text_xs()
                            .text_color(rgb(p.text_muted))
                            .child(format!("会话 #{}  /  {}", t.id, self.tab_detail(t))),
                    )
                });
        }
        let maximized = w.is_maximized();
        let jobs = self.visible_jobs();
        let running = jobs.iter().filter(|j| j.state.active()).count();
        let conflicts = jobs.iter().filter(|j| transfers::is_conflict(j)).count();
        let failed = jobs
            .iter()
            .filter(|j| {
                matches!(j.state, protocol::files::State::Failed(_)) && !transfers::is_conflict(j)
            })
            .count();
        bar.child(
            div()
                .flex_1()
                .h_full()
                .window_control_area(WindowControlArea::Drag),
        )
        .when(available, |b| {
            b.child(
                Button::new("queue")
                    .debug_selector(|| "queue".into())
                    .ghost()
                    .icon(icons::glyph("transfer"))
                    .when(running + conflicts + failed > 0, |b| {
                        b.compact().label(if conflicts > 0 {
                            format!("待处理 {conflicts}")
                        } else if failed > 0 {
                            format!("失败 {failed}")
                        } else {
                            running.to_string()
                        })
                    })
                    .tooltip("全部会话的传输队列")
                    .on_click(cx.listener(|ui, _, _, cx| {
                        ui.queue_visible = true;
                        ui.error = None;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("settings")
                    .ghost()
                    .icon(icons::glyph("settings"))
                    .tooltip("设置")
                    .on_click(cx.listener(move |ui, _, w, cx| {
                        ui.open_settings(
                            if terminal {
                                settings::Section::Terminal
                            } else {
                                settings::Section::Appearance
                            },
                            w,
                            cx,
                        )
                    })),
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

    fn dismiss_close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.closing = None;
        if let Some(handle) = self.before_dialog.take() {
            handle.focus(w);
        } else {
            self.restore_focus(w, cx);
        }
        cx.notify();
    }

    pub fn exit_panel(&self, action: Close, cx: &mut Context<Self>) -> Div {
        let p = theme::p();
        let window = matches!(action, Close::Window);
        let mut panel = theme::card_chrome(if window { 478. } else { 420. })
            .p(px(24.))
            .gap(px(12.));
        let mut actions = div()
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .pt_3()
            .child(
                Button::new("dismiss")
                    .h(px(34.))
                    .px_4()
                    .label("取消")
                    .on_click(cx.listener(|ui, _, w, cx| ui.dismiss_close(w, cx))),
            );
        let heading = |title: &'static str| {
            div()
                .text_size(px(17.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title)
        };
        let detail = || {
            div()
                .text_size(px(13.))
                .line_height(px(21.))
                .text_color(rgb(p.text_muted))
        };
        match action {
            Close::Tab(id) => {
                let tab = self.tabs.iter().find(|t| t.id == id);
                let busy = self.jobs.iter().any(|t| {
                    (t.session == id || t.plan.options.peer == Some(id)) && t.state.active()
                });
                let tunnels = self.tunnels.iter().filter(|t| t.session == id).count();
                panel = panel
                    .child(heading(if busy {
                        "传输尚未完成"
                    } else {
                        "结束此会话？"
                    }))
                    .when_some(tab, |panel, t| {
                        panel.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(icons::icon(
                                    if t.local { "terminal" } else { "server" },
                                    16.,
                                    p.text_muted,
                                ))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(14.))
                                        .child(self.tab_detail(t)),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(12.))
                                        .text_color(rgb(p.text_dim))
                                        .child(format!("#{id}")),
                                ),
                        )
                    })
                    .child(detail().child(if busy {
                        "请等待传输完成，或先在传输队列中取消任务。"
                    } else if tab.is_some_and(|t| !t.online) {
                        "该会话已断开，关闭标签后将清除终端显示记录。"
                    } else if tab.is_some_and(|t| t.local) {
                        "将关闭本地终端，正在运行的命令可能会中断。"
                    } else {
                        "将断开当前连接，其他会话不受影响。"
                    }))
                    .when(tunnels > 0 && !busy, |d| {
                        d.child(
                            detail()
                                .text_color(rgb(p.warn))
                                .child(format!("同时停止此会话的 {tunnels} 条端口转发。")),
                        )
                    });
                if !busy {
                    actions = actions.child(
                        Button::new("end-session")
                            .debug_selector(|| "end-session".into())
                            .h(px(34.))
                            .danger()
                            .label("结束会话")
                            .on_click(cx.listener(move |ui, _, w, cx| {
                                ui.dismiss_close(w, cx);
                                ui.submit(Request::Close(id), "正在结束此会话…", cx);
                            })),
                    );
                }
            }
            Close::Window => {
                let jobs = self.jobs.iter().filter(|t| t.state.active()).count();
                let count = self.tabs.iter().filter(|t| t.online).count();
                let tunnels = self.tunnels.len();
                panel = panel.child(heading("关闭 EasyCatty 窗口？"))
                    .child(detail().child(if cfg!(windows) { "保留会话后，可从系统托盘重新打开窗口。选择全部退出会断开连接并停止传输和端口转发。" } else { "最小化后连接和传输将继续。全部退出会断开连接并停止传输和端口转发。" }))
                    .when(count + jobs + tunnels > 0, |d| d.child(
                        div().flex().gap_2().items_center()
                            .when(count > 0, |r| r.child(theme::pill(format!("{count} 个在线会话"),p.accent_text,p.accent_bg)))
                            .when(jobs > 0, |r| r.child(theme::pill(format!("{jobs} 个传输任务"),p.info,p.info_bg)))
                            .when(tunnels > 0, |r| r.child(theme::pill(format!("{tunnels} 条端口转发"),p.success_text,p.success_bg)))
                    ));
                actions = actions
                    .child(
                        Button::new("end-all")
                            .debug_selector(|| "end-all".into())
                            .h(px(34.))
                            .danger()
                            .outline()
                            .label("全部退出")
                            .on_click(cx.listener(|ui, _, w, cx| {
                                ui.dismiss_close(w, cx);
                                ui.submit(Request::End, "正在断开所有会话…", cx);
                            })),
                    )
                    .child(
                        Button::new("detach")
                            .debug_selector(|| "detach".into())
                            .h(px(34.))
                            .primary()
                            .label(if cfg!(windows) {
                                "保留会话并关闭窗口"
                            } else {
                                "保留会话并最小化"
                            })
                            .on_click(cx.listener(|ui, _, w, cx| {
                                if cfg!(windows) {
                                    w.remove_window();
                                } else {
                                    ui.dismiss_close(w, cx);
                                    w.minimize_window();
                                }
                            })),
                    );
            }
        }
        if let Some(ed) = self.editor.as_ref().filter(|ed| ed.dirty) {
            panel = panel
                .child(theme::alert("远程文件有未保存的修改，关闭窗口后将丢失。"))
                .child(detail().truncate().child(ed.path.clone()));
        }
        theme::scrim()
            .track_focus(&self.dialog_focus)
            .capture_key_down(cx.listener(|ui, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    ui.dismiss_close(w, cx);
                }
                cx.stop_propagation();
            }))
            .child(panel.child(actions))
    }
}
