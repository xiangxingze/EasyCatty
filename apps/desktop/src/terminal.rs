use super::*;
use protocol::{BACKGROUND, Direction, Input as Key, Style};
use std::ops::Range;

gpui::actions!(terminal, [SendTab]);

const CELL: f32 = 9.;
const LINE: f32 = 21.;
const HEADER: f32 = 56.;
const PAD: f32 = 16.;

fn special_key(key: &Keystroke) -> Option<Key> {
    if key.modifiers.platform || key.modifiers.alt {
        return None;
    }
    if key.modifiers.control {
        let bytes = key.key.as_bytes();
        if bytes.len() == 1 && bytes[0].is_ascii_alphabetic() {
            return Some(Key::Text(((bytes[0] & 0x1f) as char).to_string()));
        }
        return None;
    }
    let text = match key.key.as_str() {
        "up" => return Some(Key::Arrow(Direction::Up)),
        "down" => return Some(Key::Arrow(Direction::Down)),
        "left" => return Some(Key::Arrow(Direction::Left)),
        "right" => return Some(Key::Arrow(Direction::Right)),
        "enter" => "\r",
        "escape" => "\x1b",
        "tab" => "\t",
        "backspace" => "\x7f",
        "delete" => "\x1b[3~",
        "home" => "\x1b[H",
        "end" => "\x1b[F",
        _ => return None, // Ordinary characters arrive via the platform input handler.
    };
    Some(Key::Text(text.into()))
}

impl EasyCatty {
    pub fn grid_cell(&self, pos: Point<Pixels>, size: protocol::Size) -> (usize, u16) {
        let delta = pos - self.grid_origin;
        (
            ((f32::from(delta.y) / LINE) as usize).min(size.rows.saturating_sub(1) as usize),
            ((f32::from(delta.x) / CELL) as u16).min(size.cols.saturating_sub(1)),
        )
    }

    pub fn input(&mut self, key: Key, cx: &mut Context<Self>) {
        if self.paste.is_some() {
            return;
        }
        if self.selection.take().is_some() {
            cx.notify();
            if matches!(&key,Key::Text(s) if s=="\x1b") {
                return;
            }
        }
        if let Some(id) = self.live_id()
            && matches!(self.page, Page::Terminal(_))
            && self.requests.try_send(Request::Key(id, key)).is_err()
        {
            self.error = Some("输入未送达，队列已满或会话已断开。");
            cx.notify();
        }
    }

    fn point(&self, bounds: Bounds<Pixels>) -> Point<Pixels> {
        let cursor = match &self.page {
            Page::Terminal(frame) => frame.cursor.unwrap_or_default(),
            _ => (0, 0),
        };
        bounds.origin
            + point(
                px(f32::from(cursor.0) * CELL),
                px(f32::from(cursor.1) * LINE),
            )
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let Page::Terminal(frame) = &self.page else {
            return;
        };
        let frame = self.selection.as_ref().map_or(frame, |s| &s.frame);
        for (i, (line, spans)) in frame.lines.iter().zip(&frame.spans).enumerate() {
            for span in spans {
                let origin = bounds.origin + point(px(span.col as f32 * CELL), px(i as f32 * LINE));
                let width = px(span.cells as f32 * CELL);
                if span.style.bg != BACKGROUND {
                    window.paint_quad(fill(
                        Bounds::new(origin, size(width, px(LINE))),
                        rgb(span.style.bg),
                    ));
                }
                if span.style.underline {
                    window.paint_quad(fill(
                        Bounds::new(origin + point(px(0.), px(LINE - 2.)), size(width, px(1.))),
                        rgb(span.style.fg),
                    ));
                }
                if let Some(text) = line.get(span.start as usize..span.end as usize) {
                    draw(text, origin, span.style, window, cx);
                }
            }
            if let Some((_, cols)) = self.selection.as_ref().and_then(|sel| sel.row(i))
                && !cols.is_empty()
            {
                let origin =
                    bounds.origin + point(px(cols.start as f32 * CELL), px(i as f32 * LINE));
                window.paint_quad(fill(
                    Bounds::new(origin, size(px(cols.len() as f32 * CELL), px(LINE))),
                    rgba(0x64b5f680),
                ));
            }
        }
        if self.selection.is_some() {
            return;
        }
        let p = self.point(bounds);
        if frame.cursor.is_some() {
            window.paint_quad(fill(Bounds::new(p, size(px(2.), px(LINE))), rgb(0x5ee6be)));
        }
        if !self.composition.is_empty() {
            draw(
                &self.composition,
                p,
                Style {
                    fg: 0xffcc80,
                    bg: BACKGROUND,
                    bold: false,
                    underline: false,
                },
                window,
                cx,
            );
        }
    }

    pub fn terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Page::Terminal(frame) = &self.page else {
            unreachable!()
        };
        let viewport = window.viewport_size();
        let size = protocol::Size {
            cols: ((f32::from(viewport.width) - 2. * PAD) / CELL) as u16,
            rows: ((f32::from(viewport.height) - HEADER - tabs::HEIGHT - 2. * PAD) / LINE) as u16,
        }
        .bounded();
        if let Some(id) = self.live_id()
            && self.last_size != Some(size)
            && self
                .requests
                .try_send(Request::Key(id, Key::Resize(size)))
                .is_ok()
        {
            self.last_size = Some(size);
        }
        let online = self.live_id().is_some();
        let title = self
            .current()
            .and_then(|t| t.connection.as_ref())
            .map(|c| {
                format!(
                    "{} @ {} : {} · {}",
                    c.target.user,
                    c.target.host,
                    c.target.port,
                    self.identity_name(c.identity)
                )
            })
            .unwrap_or_else(|| "离线演示 · 不执行命令".into());
        let label = if !online {
            "已断开"
        } else if frame.demo {
            "演示中"
        } else {
            "SSH 已连接"
        };
        let focus = self.focus.clone();
        let view = cx.entity();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(0xdce6f1))
            .track_focus(&self.focus)
            .key_context("EasyCattyTerminal")
            .on_action(cx.listener(|ui, _: &clipboard::CopySelection, _, cx| {
                ui.copy(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|ui, _: &clipboard::PasteText, _, cx| {
                if ui.live_id().is_some()
                    && ui.composition.is_empty()
                    && let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
                {
                    ui.paste_text(text, cx);
                }
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|ui, _: &SendTab, _, cx| {
                if ui.composition.is_empty() {
                    ui.input(Key::Text("\t".into()), cx);
                }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|ui, event: &KeyDownEvent, _, cx| {
                if ui.composition.is_empty() {
                    if let Some(key) = special_key(&event.keystroke) {
                        cx.stop_propagation();
                        ui.input(key, cx);
                    }
                }
            }))
            .child(self.tab_bar(window, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .flex_shrink_0()
                    .justify_between()
                    .px_4()
                    .bg(rgb(0x14202e))
                    .h(px(HEADER))
                    .child(
                        div()
                            .text_color(rgb(if online { 0x5ee6be } else { 0xffa398 }))
                            .child(label),
                    )
                    .child(div().flex_1().min_w_0().truncate().text_sm().child(title))
                    .when(self.selection.is_some(), |bar| {
                        bar.child(
                            div()
                                .text_sm()
                                .child("暂停显示 · Ctrl+Shift+C 复制 · Esc 返回"),
                        )
                    })
                    .when_some(self.error, |bar, e| {
                        bar.child(div().text_sm().text_color(rgb(0xffa398)).child(e))
                    })
                    .when(!online && !frame.demo, |bar| {
                        bar.child(Button::new("reconnect").label("重新核对并连接").on_click(
                            cx.listener(|ui, _, _, cx| {
                                ui.submit(Request::New, "返回连接表单…", cx)
                            }),
                        ))
                    })
                    .when(!frame.demo && self.book.quick, |header| {
                        header.child(Button::new("quick-favorite").label("收藏主机").on_click(
                            cx.listener(|ui, _, window, cx| {
                                ui.error = ui.save_host(true, cx).err();
                                ui.focus.focus(window);
                                cx.notify();
                            }),
                        ))
                    })
                    .child(
                        Button::new("disconnect")
                            .danger()
                            .label("结束会话")
                            .on_click(cx.listener(|ui, _, _, cx| {
                                ui.closing = ui.active.map(tabs::Close::Tab);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .p(px(PAD))
                    .overflow_hidden()
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|ui, e: &MouseDownEvent, w, cx| {
                            ui.focus.focus(w);
                            ui.start_selection(e.position, cx);
                        }),
                    )
                    .on_mouse_move(cx.listener(|ui, e: &MouseMoveEvent, _, cx| {
                        if e.pressed_button == Some(MouseButton::Left) {
                            ui.drag_selection(e.position, false, cx)
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|ui, e: &MouseUpEvent, _, cx| {
                            ui.drag_selection(e.position, true, cx)
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|ui, e: &MouseUpEvent, _, cx| {
                            ui.drag_selection(e.position, true, cx)
                        }),
                    )
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, cx| {
                                window.handle_input(
                                    &focus,
                                    ElementInputHandler::new(bounds, view.clone()),
                                    cx,
                                );
                                view.update(cx, |ui, cx| {
                                    ui.grid_origin = bounds.origin;
                                    ui.paint(bounds, window, cx);
                                });
                            },
                        )
                        .size_full(),
                    ),
            )
    }
}

fn draw(text: &str, origin: Point<Pixels>, style: Style, window: &mut Window, cx: &mut App) {
    let text = text.trim_end_matches(' ');
    if text.is_empty() {
        return;
    }
    let mut face = font("Consolas");
    if style.bold {
        face.weight = FontWeight::BOLD;
    }
    let run = TextRun {
        len: text.len(),
        font: face,
        color: rgb(style.fg).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window.text_system().shape_line(
        text.to_owned().into(),
        px(16.),
        &[run],
        text.is_ascii().then_some(px(CELL)),
    );
    let _ = shaped.paint(origin, px(LINE), window, cx);
}

// Only committed text enters SSH. The IME has access to the local preedit, not the remote grid.
impl EntityInputHandler for EasyCatty {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let utf16: Vec<u16> = self.composition.encode_utf16().collect();
        String::from_utf16(utf16.get(range)?).ok()
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.composition.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.composition.is_empty()).then(|| 0..self.composition.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composition.clear();
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unmark_text(window, cx);
        if text.len() > 1 || text.contains(['\r', '\n', '\t']) {
            self.paste_text(text.to_owned(), cx);
        } else if !text.is_empty() {
            self.input(Key::Text(text.to_owned()), cx);
        }
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composition = text.to_owned();
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(Bounds::new(self.point(bounds), size(px(CELL), px(LINE))))
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{Key, Keystroke, special_key};
    #[test]
    fn editing_keys_have_distinct_encodings() {
        for (name, expected) in [
            ("enter", "\r"),
            ("tab", "\t"),
            ("backspace", "\x7f"),
            ("escape", "\x1b"),
            ("delete", "\x1b[3~"),
        ] {
            let k = Keystroke {
                key: name.into(),
                ..Default::default()
            };
            assert_eq!(special_key(&k), Some(Key::Text(expected.into())));
        }
    }

    #[test]
    fn regular_text_has_one_input_path_and_ctrl_c_is_interrupt() {
        let mut k = Keystroke {
            key: "c".into(),
            ..Default::default()
        };
        assert!(special_key(&k).is_none());
        k.modifiers.control = true;
        assert_eq!(special_key(&k), Some(Key::Text("\x03".into())));
    }
}
