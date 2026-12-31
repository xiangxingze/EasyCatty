use super::*;
use std::ops::Range;

gpui::actions!(clipboard, [CopySelection, PasteText]);

// Keep a stable viewport while selecting, even if the process below is printing.
pub struct Selection {
    pub frame: Screen,
    start: (usize, u16),
    end: (usize, u16),
    dragging: bool,
    moved: bool,
}

impl Selection {
    // UTF-8 byte limits for copying and terminal column limits for highlighting.
    // Non-ASCII spans are individual terminal cells, including combining marks.
    pub fn row(&self, y: usize) -> Option<(Range<usize>, Range<u16>)> {
        let (first, last) = (self.start.min(self.end), self.start.max(self.end));
        if y < first.0 || y > last.0 {
            return None;
        }
        let lo = if y == first.0 { first.1 } else { 0 };
        let hi = if y == last.0 {
            last.1 + 1
        } else {
            self.frame.size.cols
        };
        let mut bytes = 0..0;
        let mut cols = 0..0;
        for span in self.frame.spans.get(y)? {
            let left = span.col;
            let right = left + span.cells;
            if left >= hi || right <= lo || span.start == span.end {
                continue;
            }
            let mut a = span.start;
            let mut b = span.end;
            let mut x = left;
            let mut end = right;
            if self.frame.lines[y][a as usize..b as usize].is_ascii() {
                x = x.max(lo);
                end = end.min(hi);
                a += (x - left).min(b - a);
                b = b.min(span.start + end - left);
            }
            if bytes.is_empty() {
                bytes.start = a as usize;
                cols.start = x
            }
            bytes.end = b as usize;
            cols.end = end;
        }
        Some((bytes, cols))
    }

    pub fn text(&self) -> String {
        self.frame
            .lines
            .iter()
            .enumerate()
            .filter_map(|(i, line)| self.row(i).map(|(bytes, _)| &line[bytes]))
            .collect::<Vec<_>>()
            .join("\r\n")
    }
}

impl EasyCatty {
    pub fn start_selection(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Page::Terminal(frame) = &self.page else {
            return;
        };
        let cell = self.grid_cell(pos, frame.size);
        self.selection = Some(Selection {
            frame: frame.clone(),
            start: cell,
            end: cell,
            dragging: true,
            moved: false,
        });
        cx.notify();
    }

    pub fn drag_selection(&mut self, pos: Point<Pixels>, done: bool, cx: &mut Context<Self>) {
        let Some(sel) = &self.selection else { return };
        if !sel.dragging {
            return;
        }
        let cell = self.grid_cell(pos, sel.frame.size);
        let sel = self.selection.as_mut().unwrap();
        sel.end = cell;
        sel.dragging = !done;
        sel.moved |= !done;
        if done && !sel.moved && sel.start == sel.end {
            self.selection = None
        }
        cx.notify();
    }

    pub fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(selection) = self.selection.take() {
            let text = selection.text();
            if !text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            cx.notify();
        }
    }

    pub fn paste_text(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(id) = self.live_id() else { return };
        if !matches!(self.page, Page::Terminal(_))
            || !self.composition.is_empty()
            || self.paste.is_some()
            || text.is_empty()
        {
            return;
        }
        self.selection = None;
        self.error = None;
        if text.len() > 16_384
            || text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            self.error = Some("未粘贴：内容超过 16 KiB 或含不允许的控制字符。");
        } else if text.contains(['\r', '\n', '\t', '\u{2028}', '\u{2029}']) {
            self.paste = Some((id, text.replace("\r\n", "\n").replace('\r', "\n")));
        } else {
            self.input(protocol::Input::Text(text), cx);
        }
        cx.notify();
    }

    pub fn finish_paste(&mut self, send: bool, w: &mut Window, cx: &mut Context<Self>) {
        if let Some((id, text)) = self.paste.take()
            && send
            && self.live_id() == Some(id)
        {
            self.input(protocol::Input::Text(text.replace('\n', "\r")), cx);
        }
        self.focus.focus(w);
        cx.notify();
    }

    pub fn paste_panel(&self, id: SessionId, text: &str, cx: &mut Context<Self>) -> Div {
        let target = self
            .current()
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
        let lines = text.lines().count().max(1);
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(theme::p().canvas))
            .text_color(rgb(theme::p().text))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|ui, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    ui.finish_paste(false, w, cx)
                }
                cx.stop_propagation();
            }))
            .child(
                theme::card_chrome(620.)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pb_2()
                            .border_b_1()
                            .border_color(rgb(theme::p().border_subtle))
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("确认粘贴至标签 {id}")),
                            )
                            .child(theme::pill(
                                format!("{lines} 行 · {} 字节", text.len()),
                                theme::p().warn,
                                theme::p().warn_bg,
                            )),
                    )
                    .child(
                        div()
                            .font_family(crate::theme::MONO)
                            .text_xs()
                            .text_color(rgb(theme::p().text_muted))
                            .child(target),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(rgba(theme::p().warn_bg))
                            .border_1()
                            .border_color(rgba(0xfbbf2448))
                            .text_xs()
                            .text_color(rgb(theme::p().warn))
                            .child("↵ 将发送回车，可能立即执行命令。⇥ 表示 Tab。"),
                    )
                    .child(
                        div()
                            .id("preview")
                            .debug_selector(|| "paste-preview".into())
                            .max_h(px(280.))
                            .overflow_scroll()
                            .p_3()
                            .rounded_lg()
                            .bg(rgb(theme::p().canvas))
                            .border_1()
                            .border_color(rgb(theme::p().border_subtle))
                            .font_family(crate::theme::MONO)
                            .text_xs()
                            .child(text.replace('\t', "⇥").replace('\n', "↵\n")),
                    )
                    .child(
                        div()
                            .pt_2()
                            .border_t_1()
                            .border_color(rgb(theme::p().border_subtle))
                            .flex()
                            .justify_end()
                            .gap_3()
                            .child(
                                Button::new("cancel-paste")
                                    .small()
                                    .label("取消 (Esc)")
                                    .on_click(
                                        cx.listener(|ui, _, w, cx| ui.finish_paste(false, w, cx)),
                                    ),
                            )
                            .child(
                                Button::new("send-paste")
                                    .small()
                                    .danger()
                                    .label("确认发送")
                                    .on_click(
                                        cx.listener(|ui, _, w, cx| ui.finish_paste(true, w, cx)),
                                    ),
                            ),
                    ),
            )
    }
}
