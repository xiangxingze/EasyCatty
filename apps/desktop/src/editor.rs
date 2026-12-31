use super::*;
use gpui_component::Disableable;
use protocol::files::{Problem, TextFile};

pub const MAX_EDIT_BYTES: u64 = 512 * 1024;

pub struct RemoteEditor {
    pub session: SessionId,
    pub ticket: u64,
    pub path: String,
    pub mtime: Option<u32>,
    pub loading: bool,
    pub saving: bool,
    pub dirty: bool,
    discard: bool,
    pub saved: bool,
    pub error: Option<&'static str>,
    pub text: Entity<InputState>,
}

impl EasyCatty {
    pub fn open_remote_editor(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.live_id() else { return };
        self.browse_ticket += 1;
        let ticket = self.browse_ticket;
        let text = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .rows(22)
                .placeholder("正在从远程服务器读取 UTF-8 文本…")
        });
        cx.subscribe(
            &text,
            |ui, _, ev: &gpui_component::input::InputEvent, cx| {
                if matches!(ev, gpui_component::input::InputEvent::Change)
                    && let Some(ed) = &mut ui.editor
                    && !ed.loading
                {
                    ed.dirty = true;
                    ed.discard = false;
                    ed.saved = false;
                    ed.error = None;
                    cx.notify();
                }
            },
        )
        .detach();
        self.editor = Some(RemoteEditor {
            session: id,
            ticket,
            path: path.clone(),
            mtime: None,
            loading: true,
            saving: false,
            dirty: false,
            discard: false,
            saved: false,
            error: None,
            text,
        });
        if self
            .requests
            .try_send(Request::ReadFile(id, ticket, path))
            .is_err()
        {
            if let Some(ed) = &mut self.editor {
                ed.loading = false;
                ed.error = Some("读取请求未发出，请重试。");
            }
        }
        cx.notify();
    }

    pub fn file_content_result(
        &mut self,
        id: SessionId,
        ticket: u64,
        result: Result<TextFile, Problem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ed) = &mut self.editor else { return };
        if ed.session != id || ed.ticket != ticket {
            return;
        }
        match result {
            Ok(file) => {
                ed.path = file.path;
                ed.mtime = file.mtime;
                let entity = ed.text.clone();
                entity.update(cx, |state, cx| {
                    state.set_value(file.content, window, cx);
                    state.focus(window, cx);
                });
                if let Some(ed) = &mut self.editor {
                    ed.loading = false;
                    ed.dirty = false;
                    ed.saved = false;
                    ed.error = None;
                }
            }
            Err(problem) => {
                ed.loading = false;
                ed.error = Some(problem.message());
            }
        }
        cx.notify();
    }

    pub fn save_remote_editor(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = &self.editor else { return };
        if ed.loading || ed.saving {
            return;
        }
        if self.live_id() != Some(ed.session) {
            if let Some(ed) = &mut self.editor {
                ed.error = Some(Problem::Disconnected.message());
            }
            cx.notify();
            return;
        }
        let content = ed.text.read(cx).value().to_string();
        if content.len() as u64 > MAX_EDIT_BYTES {
            if let Some(ed) = &mut self.editor {
                ed.error = Some(Problem::TooLarge.message());
            }
            cx.notify();
            return;
        }
        self.browse_ticket += 1;
        let ticket = self.browse_ticket;
        let session = ed.session;
        let path = ed.path.clone();
        let mtime = ed.mtime;
        if self
            .requests
            .try_send(Request::WriteFile(session, ticket, path, content, mtime))
            .is_ok()
        {
            if let Some(ed) = &mut self.editor {
                ed.ticket = ticket;
                ed.saving = true;
                ed.discard = false;
                ed.saved = false;
                ed.error = None;
            }
        } else if let Some(ed) = &mut self.editor {
            ed.error = Some("保存请求未发出，请重试。");
        }
        cx.notify();
    }

    pub fn file_saved_result(
        &mut self,
        id: SessionId,
        ticket: u64,
        result: Result<Option<u32>, Problem>,
        cx: &mut Context<Self>,
    ) {
        let Some(ed) = &mut self.editor else { return };
        if ed.session != id || ed.ticket != ticket {
            return;
        }
        ed.saving = false;
        match result {
            Ok(new_mtime) => {
                ed.mtime = new_mtime;
                ed.dirty = false;
                ed.saved = true;
                ed.error = None;
            }
            Err(problem) => {
                ed.error = Some(problem.message());
            }
        }
        cx.notify();
    }

    pub fn close_remote_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ed) = &mut self.editor {
            if ed.saving {
                return;
            }
            if ed.dirty && !ed.discard {
                ed.discard = true;
                cx.notify();
                return;
            }
        }
        self.editor = None;
        if !self.transfer_view {
            self.focus.focus(window);
        }
        cx.notify();
    }

    pub fn editor_panel(&self, cx: &mut Context<Self>) -> Div {
        let ed = self.editor.as_ref().unwrap();
        let content = ed.text.read(cx).value();
        let bytes = content.len();
        let lines = if content.is_empty() {
            0
        } else {
            content.lines().count()
        };
        let (status_text, status_fg, status_bg) = if ed.loading {
            ("读取中…", theme::p().info, theme::p().info_bg)
        } else if ed.saving {
            ("正在原子写回…", theme::p().info, theme::p().info_bg)
        } else if ed.dirty {
            ("未保存", theme::p().warn, theme::p().warn_bg)
        } else if ed.saved {
            ("已原子保存", theme::p().success_text, theme::p().success_bg)
        } else {
            ("已同步", theme::p().text_muted, theme::p().elevated)
        };
        let card = div()
            .w(px(920.))
            .max_w_full()
            .h_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_5()
            .rounded_xl()
            .bg(rgb(theme::p().surface))
            .border_1()
            .border_color(rgb(theme::p().border))
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icons::icon("file", 15., theme::p().accent_text))
                            .child(
                                div()
                                    .font_family(crate::theme::MONO)
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::p().text))
                                    .truncate()
                                    .child(format!(
                                        "{}  ·  {}",
                                        self.current()
                                            .map(|t| self.tab_name(t))
                                            .unwrap_or_default(),
                                        ed.path
                                    )),
                            )
                            .child(theme::pill("原子写回", theme::p().info, theme::p().info_bg))
                            .child(theme::pill(status_text, status_fg, status_bg)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_shrink_0()
                            .child(
                                Button::new("editor-save")
                                    .debug_selector(|| "editor-save".into())
                                    .small()
                                    .primary()
                                    .disabled(ed.loading || ed.saving || !ed.dirty)
                                    .label(if ed.saving { "保存中…" } else { "保存" })
                                    .on_click(cx.listener(|ui, _, _, cx| {
                                        ui.save_remote_editor(cx);
                                    })),
                            )
                            .child(
                                Button::new("editor-close")
                                    .small()
                                    .disabled(ed.saving)
                                    .label(if ed.discard {
                                        "确认放弃修改"
                                    } else if self.files_visible() {
                                        "返回文件"
                                    } else {
                                        "返回终端"
                                    })
                                    .on_click(cx.listener(|ui, _, w, cx| {
                                        ui.close_remote_editor(w, cx);
                                    })),
                            ),
                    ),
            )
            .when(ed.discard, |d| {
                d.child(
                    div()
                        .flex()
                        .gap_3()
                        .items_center()
                        .child("返回将丢失未保存的修改。")
                        .child(
                            Button::new("continue-edit")
                                .small()
                                .label("继续编辑")
                                .on_click(cx.listener(|ui, _, _, cx| {
                                    if let Some(ed) = &mut ui.editor {
                                        ed.discard = false;
                                    }
                                    cx.notify();
                                })),
                        ),
                )
            })
            .when_some(ed.error, |col, err| col.child(theme::alert(err)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .font_family(crate::theme::MONO)
                    .child(
                        Input::new(&ed.text)
                            .disabled(ed.loading || ed.saving)
                            .h_full(),
                    ),
            )
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(rgb(theme::p().text_dim))
                    .child(format!(
                        "{lines} 行 · {} / 512 KB · UTF-8",
                        theme::format_bytes(bytes as u64)
                    ))
                    .child("写入临时文件并核对远端版本后通过 POSIX 原子替换，不破坏原配置"),
            );
        Self::centered(card)
    }
}
