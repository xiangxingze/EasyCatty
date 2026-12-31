use super::*;

impl EasyCatty {
    pub(crate) fn open_snippets(&mut self, cx: &mut Context<Self>) {
        self.queue_visible = false;
        self.drawer = None;
        self.error = self.book.refresh().err();
        self.page = Page::Snippets;
        cx.notify();
    }

    pub(crate) fn select_snippet(&mut self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        self.book.editing_snippet = id;
        let current = self.book.snippets.iter().find(|s| s.id == id).cloned();
        let (name, cat, cmd) = current
            .map(|s| (s.name, s.category, s.command))
            .unwrap_or_default();
        self.book
            .snippet_name
            .update(cx, |s, cx| s.set_value(name, w, cx));
        self.book
            .snippet_category
            .update(cx, |s, cx| s.set_value(cat, w, cx));
        self.book
            .snippet_command
            .update(cx, |s, cx| s.set_value(cmd, w, cx));
        self.error = None;
        cx.notify();
    }

    pub(crate) fn save_snippet(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let name = self.book.snippet_name.read(cx).value().to_string();
        let category = self.book.snippet_category.read(cx).value().to_string();
        let command = self.book.snippet_command.read(cx).value().to_string();
        let id = self.book.editing_snippet;
        match self
            .book
            .library()
            .and_then(|db| db.save_snippet(id, &name, &category, &command))
            .and_then(|saved_id| {
                self.book.refresh()?;
                Ok(saved_id)
            }) {
            Ok(saved_id) => self.select_snippet(saved_id, w, cx),
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }

    pub(crate) fn delete_snippet(&mut self, id: i64, w: &mut Window, cx: &mut Context<Self>) {
        match self
            .book
            .library()
            .and_then(|db| db.remove_snippet(id))
            .and_then(|()| self.book.refresh())
        {
            Ok(()) => {
                if self.book.editing_snippet == id {
                    self.select_snippet(0, w, cx);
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

    pub(crate) fn send_snippet(
        &mut self,
        command: String,
        execute: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.live_id().is_none() || !matches!(self.page, Page::Terminal(_)) {
            return;
        }
        if !self.composition.is_empty() {
            self.error = Some("请先完成或取消当前输入法组词。");
            cx.notify();
            return;
        }
        // Multi-line or tabbed snippets always go through the paste confirmation preview.
        if command.contains(['\r', '\n', '\t', '\u{2028}', '\u{2029}']) {
            self.paste_text(command, cx);
            return;
        }
        let payload = if execute {
            format!("{command}\r")
        } else {
            command
        };
        self.error = None;
        self.input(protocol::Input::Text(payload), cx);
        self.focus.focus(w);
        cx.notify();
    }

    pub(crate) fn snippets_panel(&self, cx: &mut Context<Self>) -> Div {
        let editing = self.book.editing_snippet;
        let mut list = div().flex().flex_col().gap_2();
        if self.book.snippets.is_empty() {
            list = list.child(
                div()
                    .p_6()
                    .rounded_xl()
                    .bg(rgb(theme::p().surface))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::p().text))
                            .child("暂无命令片段"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::p().text_muted))
                            .child("在右侧新建常用排查、部署或日志查看命令后，即可在终端右侧抽屉一键填入或运行。"),
                    ),
            );
        } else {
            for snippet in &self.book.snippets {
                let id = snippet.id;
                let selected = editing == id;
                let cmd_copy = snippet.command.clone();
                let preview = snippet
                    .command
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                let multiline = snippet.command.contains('\n');
                list = list.child(
                    div()
                        .id(("snippet-row", id as usize))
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
                        .hover(|s| {
                            if selected {
                                s.bg(rgb(theme::p().selected))
                            } else {
                                s.bg(rgb(theme::p().elevated))
                            }
                        })
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .gap_2()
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
                                        .min_w_0()
                                        .child(icons::icon("code", 14., theme::p().accent_text))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(theme::p().text))
                                                .child(snippet.name.clone()),
                                        )
                                        .when(!snippet.category.is_empty(), |r| {
                                            r.child(theme::chip(
                                                snippet.category.clone(),
                                                theme::p().text_muted,
                                            ))
                                        })
                                        .when(multiline, |r| {
                                            r.child(theme::pill(
                                                "多行确认",
                                                theme::p().warn,
                                                theme::p().warn_bg,
                                            ))
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .flex_shrink_0()
                                        .child(
                                            Button::new(("copy-snippet", id as usize))
                                                .xsmall()
                                                .ghost()
                                                .label("复制")
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.stop_propagation();
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(cmd_copy.clone()),
                                                    );
                                                })),
                                        )
                                        .child(
                                            Button::new(("del-snippet", id as usize))
                                                .xsmall()
                                                .ghost()
                                                .label("删除")
                                                .on_click(cx.listener(move |ui, _, w, cx| {
                                                    cx.stop_propagation();
                                                    ui.delete_snippet(id, w, cx);
                                                })),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .px(px(10.))
                                .py(px(6.))
                                .rounded_md()
                                .bg(rgb(theme::p().canvas))
                                .border_1()
                                .border_color(rgb(theme::p().border_subtle))
                                .font_family(crate::theme::MONO)
                                .text_xs()
                                .text_color(rgb(theme::p().text_muted))
                                .truncate()
                                .child(if multiline {
                                    format!("{preview} …")
                                } else {
                                    preview
                                }),
                        )
                        .on_click(cx.listener(move |ui, _, w, cx| ui.select_snippet(id, w, cx))),
                );
            }
        }

        let editor = theme::section_card()
            .w(px(360.))
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(theme::section_label(if editing == 0 {
                        "新建片段"
                    } else {
                        "编辑片段"
                    }))
                    .when(editing != 0, |row| {
                        row.child(
                            Button::new("new-snippet")
                                .xsmall()
                                .ghost()
                                .label("新建")
                                .on_click(cx.listener(|ui, _, w, cx| ui.select_snippet(0, w, cx))),
                        )
                    }),
            )
            .child(field("名称", &self.book.snippet_name, 0))
            .child(field("分组（可选）", &self.book.snippet_category, 1))
            .child(field("命令内容", &self.book.snippet_command, 2))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::p().text_dim))
                    .child("单行命令可在终端中一键执行或填入；多行命令发送前会弹出安全确认预览。"),
            )
            .child(
                div().pt_2().flex().justify_end().gap_2().child(
                    Button::new("save-snippet")
                        .small()
                        .primary()
                        .label(if editing == 0 {
                            "保存片段"
                        } else {
                            "更新片段"
                        })
                        .on_click(cx.listener(|ui, _, w, cx| ui.save_snippet(w, cx))),
                ),
            );

        div()
            .flex()
            .items_start()
            .gap_5()
            .child(div().flex_1().min_w_0().child(list))
            .child(editor)
    }

    pub(crate) fn snippet_drawer(&self, cx: &mut Context<Self>) -> Div {
        let mut rows = div()
            .id("terminal-snippet-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_2();
        if self.book.snippets.is_empty() {
            rows = rows.child(
                div()
                    .p_4()
                    .rounded_lg()
                    .bg(rgb(theme::p().canvas))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .text_xs()
                    .text_color(rgb(theme::p().text_muted))
                    .child("暂无命令片段，可在工作台「命令片段」中新增常用命令。"),
            );
        } else {
            for snippet in &self.book.snippets {
                let id = snippet.id;
                let run_cmd = snippet.command.clone();
                let fill_cmd = snippet.command.clone();
                let copy_cmd = snippet.command.clone();
                let multiline = snippet.command.contains('\n');
                let preview = snippet
                    .command
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                rows = rows.child(
                    div()
                        .p(px(10.))
                        .rounded_lg()
                        .bg(rgb(theme::p().canvas))
                        .border_1()
                        .border_color(rgb(theme::p().border_subtle))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_1()
                                .child(
                                    div()
                                        .truncate()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::p().text))
                                        .child(snippet.name.clone()),
                                )
                                .when(!snippet.category.is_empty(), |r| {
                                    r.child(theme::chip(
                                        snippet.category.clone(),
                                        theme::p().text_dim,
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .font_family(crate::theme::MONO)
                                .text_xs()
                                .text_color(rgb(theme::p().text_muted))
                                .truncate()
                                .child(if multiline {
                                    format!("{preview} …")
                                } else {
                                    preview
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap_1()
                                .child(
                                    Button::new(("drawer-copy", id as usize))
                                        .xsmall()
                                        .ghost()
                                        .label("复制")
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copy_cmd.clone(),
                                            ));
                                        })),
                                )
                                .child(
                                    Button::new(("drawer-fill", id as usize))
                                        .xsmall()
                                        .ghost()
                                        .label("填入")
                                        .on_click(cx.listener(move |ui, _, w, cx| {
                                            ui.send_snippet(fill_cmd.clone(), false, w, cx);
                                        })),
                                )
                                .child(
                                    Button::new(("drawer-run", id as usize))
                                        .xsmall()
                                        .primary()
                                        .label(if multiline { "预览" } else { "运行" })
                                        .on_click(cx.listener(move |ui, _, w, cx| {
                                            ui.send_snippet(run_cmd.clone(), true, w, cx);
                                        })),
                                ),
                        ),
                );
            }
        }
        div()
            .w(px(292.))
            .h_full()
            .flex_shrink_0()
            .bg(rgb(theme::p().surface))
            .border_l_1()
            .border_color(rgb(theme::p().border_subtle))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(40.))
                    .flex_shrink_0()
                    .px_3()
                    .border_b_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icons::icon("code", 13., theme::p().accent_text))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::p().text))
                                    .child("命令片段"),
                            )
                            .child(theme::pill(
                                self.book.snippets.len().to_string(),
                                theme::p().text_muted,
                                theme::p().accent_bg,
                            )),
                    )
                    .child(
                        div()
                            .id("close-snippet-drawer")
                            .w(px(24.))
                            .h(px(24.))
                            .rounded_md()
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(rgb(theme::p().elevated)))
                            .child(icons::icon("win-close", 11., theme::p().text_muted))
                            .on_click(cx.listener(|ui, _, w, cx| {
                                ui.snippets_visible = false;
                                ui.focus.focus(w);
                                cx.notify();
                            })),
                    ),
            )
            .child(rows)
    }
}
