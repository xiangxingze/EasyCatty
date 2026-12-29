use super::*;
use protocol::{BACKGROUND, Direction, Input as Key, Style};
use std::ops::Range;

gpui::actions!(terminal, [SendTab, FocusSearch]);

const BAR: f32 = 38.;
const HEADER: f32 = 44.;
const PANE_BAR: f32 = 28.;
const PAD: f32 = 12.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitAxis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Split {
    pub axis: SplitAxis,
    pub first: SessionId,
    pub second: SessionId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeywordKind {
    Danger,
    Warn,
    Success,
    Info,
}

pub fn find_keyword_highlights(line: &str) -> Vec<(usize, usize, KeywordKind)> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
            i += 1;
        }
        let end = i;
        if start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
            continue;
        }
        let len = end - start;
        if !(4..=10).contains(&len) {
            continue;
        }
        let mut upper = [0u8; 10];
        for (dst, &src) in upper.iter_mut().zip(&bytes[start..end]) {
            *dst = src.to_ascii_uppercase();
        }
        let kind = match &upper[..len] {
            b"ERROR" | b"FATAL" | b"PANIC" | b"FAILED" | b"FAIL" | b"CRITICAL" | b"EXCEPTION"
            | b"DENIED" => Some(KeywordKind::Danger),
            b"WARN" | b"WARNING" | b"TIMEOUT" | b"RETRY" | b"DEPRECATED" => Some(KeywordKind::Warn),
            b"SUCCESS" | b"PASSED" | b"ACTIVE" | b"RUNNING" | b"CONNECTED" | b"READY" => {
                Some(KeywordKind::Success)
            }
            b"INFO" | b"NOTICE" => Some(KeywordKind::Info),
            _ => None,
        };
        if let Some(kind) = kind {
            out.push((start, end, kind));
        }
    }
    out
}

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
    fn cell(&self) -> f32 {
        self.font_size * 9. / 16.
    }
    fn line(&self) -> f32 {
        self.font_size + 5.
    }
    pub fn zoom(&mut self, delta: f32, w: &mut Window, cx: &mut Context<Self>) {
        self.font_size = (self.font_size + delta).clamp(10., 30.);
        self.selection = None;
        self.last_size = None;
        self.split_sizes.clear();
        self.focus.focus(w);
        cx.notify();
    }
    pub fn split_other(&self) -> Option<SessionId> {
        let split = self.split?;
        let active = self.active?;
        if split.first == active {
            Some(split.second)
        } else if split.second == active {
            Some(split.first)
        } else {
            None
        }
    }
    pub fn start_split(&mut self, axis: SplitAxis, cx: &mut Context<Self>) {
        let Some(active) = self.active else { return };
        if let Some(split) = &mut self.split {
            split.axis = axis;
            self.split_sizes.clear();
            cx.notify();
            return;
        }
        let other = self
            .tabs
            .iter()
            .rev()
            .find(|t| t.id != active && t.online)
            .or_else(|| self.tabs.iter().rev().find(|t| t.id != active))
            .map(|t| t.id);
        if let Some(other) = other {
            self.split = Some(Split {
                axis,
                first: active,
                second: other,
            });
            self.last_size = None;
            self.split_sizes.clear();
            let _ = self.requests.try_send(Request::Watch(Some(other)));
            cx.notify();
        } else {
            self.pending_split = Some((axis, active));
            if self.requests.try_send(Request::Local).is_err() {
                self.pending_split = None;
                self.error = Some("无法创建分屏终端，请重试。");
                cx.notify();
            }
        }
    }
    pub fn swap_split(&mut self, cx: &mut Context<Self>) {
        if let Some(split) = &mut self.split {
            std::mem::swap(&mut split.first, &mut split.second);
            cx.notify();
        }
    }
    pub fn close_split(&mut self, cx: &mut Context<Self>) {
        if self.split.take().is_some() {
            self.split_frames.clear();
            self.split_sizes.clear();
            self.last_size = None;
            let _ = self.requests.try_send(Request::Watch(None));
            cx.notify();
        }
    }
    pub fn focus_split_pane(&mut self, target: SessionId, w: &mut Window, cx: &mut Context<Self>) {
        if self.active == Some(target) {
            self.focus.focus(w);
            return;
        }
        let prev = self.active;
        if self.requests.try_send(Request::Select(target)).is_ok() {
            if let Some(prev) = prev {
                let _ = self.requests.try_send(Request::Watch(Some(prev)));
            }
            self.selection = None;
            self.paste = None;
            self.files = None;
            self.editor = None;
            self.error = None;
            self.focus.focus(w);
        }
        cx.notify();
    }
    pub fn toggle_session_log(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.live_id() else { return };
        if self.requests.try_send(Request::ToggleLog(id)).is_err() {
            self.error = Some("日志状态切换失败，请重试。");
        }
        cx.notify();
    }
    pub fn viewport(&mut self, action: protocol::View, cx: &mut Context<Self>) {
        let Some(id) = self.active else { return };
        self.selection = None;
        if self.requests.try_send(Request::View(id, action)).is_err() {
            self.error = Some("视图未更新，请重试。");
        }
        cx.notify();
    }
    pub fn find_text(&mut self, older: bool, cx: &mut Context<Self>) {
        let text = self.search.read(cx).value().to_string();
        if !matches!(self.page, Page::Terminal(_)) || self.paste.is_some() || self.closing.is_some()
        {
            return;
        }
        if text.trim().is_empty() || text.len() > 256 {
            self.error = Some("请输入 1–256 字节的查找文本。");
            cx.notify();
            return;
        }
        self.error = None;
        self.highlight = text.clone();
        self.viewport(protocol::View::Find { text, older }, cx);
    }
    fn history_bar(&self, frame: &Screen, cx: &mut Context<Self>) -> Div {
        let scrolled = frame.offset > 0;
        let log_file = self.current().and_then(|t| t.log_file.clone());
        div()
            .flex()
            .flex_shrink_0()
            .h(px(BAR))
            .items_center()
            .gap_2()
            .px_3()
            .bg(rgb(theme::p().chrome))
            .border_t_1()
            .border_color(rgb(theme::p().border_subtle))
            .text_xs()
            .child(div().w(px(188.)).child(Input::new(&self.search).xsmall()))
            .child(
                Button::new("find-up")
                    .xsmall()
                    .ghost()
                    .label("上一个")
                    .on_click(cx.listener(|ui, _, _, cx| ui.find_text(true, cx))),
            )
            .child(
                Button::new("find-down")
                    .xsmall()
                    .ghost()
                    .label("下一个")
                    .on_click(cx.listener(|ui, _, _, cx| ui.find_text(false, cx))),
            )
            .when(
                frame.found == Some(false) && !self.highlight.is_empty(),
                |bar| bar.child(theme::pill("未找到", theme::p().warn, theme::p().warn_bg)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .truncate()
                            .px_2()
                            .py(px(2.))
                            .rounded_full()
                            .when(scrolled, |d| d.bg(rgba(theme::p().accent_bg)))
                            .text_color(rgb(if scrolled {
                                theme::p().accent_text
                            } else {
                                theme::p().text_dim
                            }))
                            .child(format!("回看 {} / {} 行", frame.offset, frame.history)),
                    )
                    .when_some(log_file, |row, name| {
                        row.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .px_2()
                                .py(px(2.))
                                .rounded_full()
                                .bg(rgba(theme::p().danger_bg))
                                .text_color(rgb(theme::p().danger))
                                .font_family("Consolas")
                                .truncate()
                                .child(theme::dot(theme::p().danger))
                                .child(format!("日志: {name}")),
                        )
                    }),
            )
            .child(
                Button::new("tail")
                    .xsmall()
                    .ghost()
                    .label("回到底部")
                    .on_click(cx.listener(|ui, _, w, cx| {
                        ui.viewport(protocol::View::Bottom, cx);
                        ui.focus.focus(w)
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .rounded_md()
                    .bg(rgb(theme::p().surface))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .child(
                        Button::new("minus")
                            .xsmall()
                            .ghost()
                            .label("−")
                            .on_click(cx.listener(|ui, _, w, cx| ui.zoom(-1., w, cx))),
                    )
                    .child(
                        div()
                            .px_1()
                            .font_family("Consolas")
                            .text_xs()
                            .text_color(rgb(theme::p().text_muted))
                            .child(format!("{:.0}px", self.font_size)),
                    )
                    .child(
                        Button::new("plus")
                            .xsmall()
                            .ghost()
                            .label("＋")
                            .on_click(cx.listener(|ui, _, w, cx| ui.zoom(1., w, cx))),
                    ),
            )
            .child(
                Button::new("clear-screen")
                    .xsmall()
                    .ghost()
                    .label("清屏")
                    .on_click(cx.listener(|ui, _, w, cx| {
                        ui.viewport(protocol::View::Clear, cx);
                        ui.focus.focus(w)
                    })),
            )
    }

    pub fn grid_cell(&self, pos: Point<Pixels>, size: protocol::Size) -> (usize, u16) {
        let delta = pos - self.grid_origin;
        (
            ((f32::from(delta.y) / self.line()) as usize).min(size.rows.saturating_sub(1) as usize),
            ((f32::from(delta.x) / self.cell()) as u16).min(size.cols.saturating_sub(1)),
        )
    }

    pub fn input(&mut self, key: Key, cx: &mut Context<Self>) {
        if self.paste.is_some()
            || self.queue_visible
            || self.tunnels_visible
            || self.proposed.is_some()
        {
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
                px(f32::from(cursor.0) * self.cell()),
                px(f32::from(cursor.1) * self.line()),
            )
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let Page::Terminal(frame) = &self.page else {
            return;
        };
        let frame = self.selection.as_ref().map_or(frame, |s| &s.frame);
        self.paint_screen(frame, true, bounds, window, cx);
    }

    fn paint_screen(
        &self,
        frame: &Screen,
        is_active: bool,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        for (i, (line, spans)) in frame.lines.iter().zip(&frame.spans).enumerate() {
            for span in spans {
                let origin = bounds.origin
                    + point(
                        px(span.col as f32 * self.cell()),
                        px(i as f32 * self.line()),
                    );
                let width = px(span.cells as f32 * self.cell());
                if span.style.bg != BACKGROUND {
                    window.paint_quad(fill(
                        Bounds::new(origin, size(width, px(self.line()))),
                        rgb(span.style.bg),
                    ));
                }
                if span.style.underline {
                    window.paint_quad(fill(
                        Bounds::new(
                            origin + point(px(0.), px(self.line() - 2.)),
                            size(width, px(1.)),
                        ),
                        rgb(span.style.fg),
                    ));
                }
                if let Some(text) = line.get(span.start as usize..span.end as usize) {
                    self.draw(text, origin, span.style, window, cx);
                }
            }
            if self.keyword_highlight {
                for (a, end, kind) in find_keyword_highlights(line) {
                    let Some(span) = spans.iter().find(|s| {
                        (s.start as usize) <= a
                            && (s.end as usize) >= end
                            && s.style.bg == BACKGROUND
                    }) else {
                        continue;
                    };
                    let Some(span_text) = line.get(span.start as usize..span.end as usize) else {
                        continue;
                    };
                    if !span_text.is_ascii() {
                        continue;
                    }
                    let Some(word) = line.get(a..end) else {
                        continue;
                    };
                    let col = span.col + (a - span.start as usize) as u16;
                    let origin = bounds.origin
                        + point(px(col as f32 * self.cell()), px(i as f32 * self.line()));
                    let width = px((end - a) as f32 * self.cell());
                    let (fg, bg) = match kind {
                        KeywordKind::Danger => (theme::p().danger, theme::p().danger_bg),
                        KeywordKind::Warn => (theme::p().warn, theme::p().warn_bg),
                        KeywordKind::Success => (theme::p().success, theme::p().success_bg),
                        KeywordKind::Info => (theme::p().info, theme::p().info_bg),
                    };
                    window.paint_quad(fill(
                        Bounds::new(origin, size(width, px(self.line()))),
                        rgba(bg),
                    ));
                    self.draw(
                        word,
                        origin,
                        Style {
                            fg,
                            bg: BACKGROUND,
                            bold: true,
                            underline: span.style.underline,
                        },
                        window,
                        cx,
                    );
                }
            }
            if is_active && !self.highlight.is_empty() {
                for (a, m) in line.match_indices(&self.highlight) {
                    let end = a + m.len();
                    let mut cells = spans
                        .iter()
                        .filter(|s| (s.end as usize) > a && (s.start as usize) < end);
                    if let Some(left) = cells.next() {
                        let right = cells.next_back().unwrap_or(left);
                        let x = left.col
                            + if line[left.start as usize..left.end as usize].is_ascii() {
                                a as u16 - left.start
                            } else {
                                0
                            };
                        let stop = right.col
                            + if line[right.start as usize..right.end as usize].is_ascii() {
                                end as u16 - right.start
                            } else {
                                right.cells
                            };
                        let origin = bounds.origin
                            + point(px(x as f32 * self.cell()), px(i as f32 * self.line()));
                        window.paint_quad(fill(
                            Bounds::new(
                                origin,
                                size(px((stop - x) as f32 * self.cell()), px(self.line())),
                            ),
                            rgba(theme::p().search_hit),
                        ));
                    }
                }
            }
            if is_active
                && let Some((_, cols)) = self.selection.as_ref().and_then(|sel| sel.row(i))
                && !cols.is_empty()
            {
                let origin = bounds.origin
                    + point(
                        px(cols.start as f32 * self.cell()),
                        px(i as f32 * self.line()),
                    );
                window.paint_quad(fill(
                    Bounds::new(
                        origin,
                        size(px(cols.len() as f32 * self.cell()), px(self.line())),
                    ),
                    rgba(theme::p().selection),
                ));
            }
        }
        if !is_active || self.selection.is_some() {
            return;
        }
        let p = self.point(bounds);
        if frame.cursor.is_some() {
            window.paint_quad(fill(
                Bounds::new(p, size(px(2.), px(self.line()))),
                rgb(theme::p().accent),
            ));
        }
        if !self.composition.is_empty() {
            self.draw(
                &self.composition,
                p,
                Style {
                    fg: theme::p().warn,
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
        let sftp_w = if self.files.is_some() {
            files::WIDTH
        } else {
            0.
        };
        let drawer_w = if self.snippets_visible {
            292.
        } else if self.monitor_visible {
            monitor::WIDTH
        } else if self.ai_visible {
            ai::WIDTH
        } else {
            0.
        };
        let body_w = (f32::from(viewport.width) - sftp_w - drawer_w).max(200.);
        let body_h = (f32::from(viewport.height) - BAR - HEADER - tabs::HEIGHT).max(120.);
        if let Some(split) = self.split {
            let (pane_w, pane_h) = match split.axis {
                SplitAxis::Horizontal => ((body_w - 1.) / 2., body_h - PANE_BAR),
                SplitAxis::Vertical => (body_w, (body_h - 1.) / 2. - PANE_BAR),
            };
            let pane_size = protocol::Size {
                cols: ((pane_w - 2. * PAD) / self.cell()) as u16,
                rows: ((pane_h - 2. * PAD) / self.line()) as u16,
            }
            .bounded();
            for id in [split.first, split.second] {
                if self.tabs.iter().any(|t| t.id == id && t.online)
                    && self.split_sizes.get(&id) != Some(&pane_size)
                    && self
                        .requests
                        .try_send(Request::Key(id, Key::Resize(pane_size)))
                        .is_ok()
                {
                    self.split_sizes.insert(id, pane_size);
                }
            }
        } else {
            let size = protocol::Size {
                cols: ((body_w - 2. * PAD) / self.cell()) as u16,
                rows: ((body_h - 2. * PAD) / self.line()) as u16,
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
        }
        let online = self.live_id().is_some();
        let is_local = self.current().is_some_and(|t| t.local);
        let is_logging = self.current().and_then(|t| t.log_file.as_ref()).is_some();
        let title = if is_local {
            "本机终端 (ConPTY) · 后台托管".into()
        } else {
            self.current()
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
                .unwrap_or_else(|| "离线演示 · 不执行命令".into())
        };
        let label = if !online {
            "已断开"
        } else if is_local {
            "本地终端"
        } else if frame.demo {
            "演示中"
        } else {
            "SSH 已连接"
        };
        let (status_fg, status_bg, status_dot) = if !online {
            (theme::p().danger, theme::p().danger_bg, theme::p().danger)
        } else if is_local {
            (
                theme::p().accent_text,
                theme::p().accent_bg,
                theme::p().accent,
            )
        } else if frame.demo {
            (theme::p().info, theme::p().info_bg, theme::p().info)
        } else {
            (
                theme::p().success_text,
                theme::p().success_bg,
                theme::p().success,
            )
        };
        let focus = self.focus.clone();
        let view = cx.entity();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(theme::p().text))
            .child(self.tab_bar(window, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .justify_between()
                    .px_3()
                    .bg(rgb(theme::p().surface))
                    .border_b_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .h(px(HEADER))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py(px(3.))
                            .rounded_full()
                            .bg(rgba(status_bg))
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(status_fg))
                            .child(theme::dot(status_dot))
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family("Consolas")
                            .text_xs()
                            .text_color(rgb(theme::p().text_muted))
                            .child(title),
                    )
                    .when(self.selection.is_some(), |bar| {
                        bar.child(theme::pill(
                            "暂停显示 · Ctrl+Shift+C 复制 · Esc 返回",
                            theme::p().info,
                            theme::p().info_bg,
                        ))
                    })
                    .when_some(self.error, |bar, e| {
                        bar.child(theme::pill(e, theme::p().danger, theme::p().danger_bg))
                    })
                    .when(!self.jobs.is_empty(), |bar| {
                        bar.child(
                            Button::new("queue")
                                .debug_selector(|| "queue".into())
                                .xsmall()
                                .label(format!(
                                    "传输 ({})",
                                    self.jobs.iter().filter(|t| t.state.active()).count()
                                ))
                                .on_click(cx.listener(|ui, _, _, cx| {
                                    ui.error = None;
                                    ui.queue_visible = true;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(online, |bar| {
                        if let Some(split) = self.split {
                            bar.child(
                                Button::new("split-axis")
                                    .xsmall()
                                    .label(if split.axis == SplitAxis::Horizontal {
                                        "切上下"
                                    } else {
                                        "切左右"
                                    })
                                    .on_click(cx.listener(move |ui, _, _, cx| {
                                        let next = if split.axis == SplitAxis::Horizontal {
                                            SplitAxis::Vertical
                                        } else {
                                            SplitAxis::Horizontal
                                        };
                                        ui.start_split(next, cx);
                                    })),
                            )
                            .child(
                                Button::new("split-swap")
                                    .xsmall()
                                    .ghost()
                                    .label("换屏")
                                    .on_click(cx.listener(|ui, _, _, cx| ui.swap_split(cx))),
                            )
                            .child(
                                Button::new("split-close")
                                    .xsmall()
                                    .primary()
                                    .label("退出分屏")
                                    .on_click(cx.listener(|ui, _, _, cx| ui.close_split(cx))),
                            )
                        } else {
                            bar.child(
                                Button::new("split-h")
                                    .xsmall()
                                    .ghost()
                                    .label("左右分屏")
                                    .on_click(cx.listener(|ui, _, _, cx| {
                                        ui.start_split(SplitAxis::Horizontal, cx);
                                    })),
                            )
                            .child(
                                Button::new("split-v")
                                    .xsmall()
                                    .ghost()
                                    .label("上下分屏")
                                    .on_click(cx.listener(|ui, _, _, cx| {
                                        ui.start_split(SplitAxis::Vertical, cx);
                                    })),
                            )
                        }
                    })
                    .child({
                        let btn = Button::new("toggle-highlight").xsmall().label("高亮");
                        let btn = if self.keyword_highlight {
                            btn.primary()
                        } else {
                            btn.ghost()
                        };
                        btn.on_click(cx.listener(|ui, _, w, cx| {
                            ui.keyword_highlight = !ui.keyword_highlight;
                            ui.focus.focus(w);
                            cx.notify();
                        }))
                    })
                    .when(online && !frame.demo, |bar| {
                        let btn = Button::new("toggle-log").xsmall().label(if is_logging {
                            "● 停止日志"
                        } else {
                            "记录日志"
                        });
                        let btn = if is_logging {
                            btn.danger()
                        } else {
                            btn.ghost()
                        };
                        bar.child(btn.on_click(cx.listener(|ui, _, w, cx| {
                            ui.toggle_session_log(cx);
                            ui.focus.focus(w);
                        })))
                    })
                    .when(online, |bar| {
                        let btn = Button::new("toggle-snippets").xsmall().label(
                            if self.snippets_visible {
                                "收起片段"
                            } else {
                                "片段"
                            },
                        );
                        let btn = if self.snippets_visible {
                            btn.primary()
                        } else {
                            btn
                        };
                        bar.child(btn.on_click(cx.listener(|ui, _, w, cx| {
                            ui.snippets_visible = !ui.snippets_visible;
                            if ui.snippets_visible {
                                ui.monitor_visible = false;
                                ui.monitor.generation += 1;
                                ui.ai_visible = false;
                            }
                            ui.last_size = None;
                            ui.split_sizes.clear();
                            ui.focus.focus(w);
                            cx.notify();
                        })))
                    })
                    .when(online && !frame.demo, |bar| {
                        let btn =
                            Button::new("toggle-monitor")
                                .xsmall()
                                .label(if self.monitor_visible {
                                    "收起监控"
                                } else {
                                    "监控"
                                });
                        let btn = if self.monitor_visible {
                            btn.primary()
                        } else {
                            btn.ghost()
                        };
                        bar.child(
                            btn.on_click(cx.listener(|ui, _, w, cx| ui.toggle_monitor(w, cx))),
                        )
                    })
                    .when(online && !frame.demo, |bar| {
                        let btn = Button::new("toggle-ai").xsmall().label(if self.ai_visible {
                            "收起 Agent"
                        } else {
                            "AI Agent"
                        });
                        let btn = if self.ai_visible {
                            btn.primary()
                        } else {
                            btn.ghost()
                        };
                        bar.child(btn.on_click(cx.listener(|ui, _, w, cx| ui.toggle_ai(w, cx))))
                    })
                    .when(online && !frame.demo && !is_local, |bar| {
                        let count = self
                            .tunnels
                            .iter()
                            .filter(|t| Some(t.session) == self.active)
                            .count();
                        bar.child(
                            Button::new("terminal-tunnels")
                                .xsmall()
                                .label(if count > 0 {
                                    format!("转发 ({count})")
                                } else {
                                    "转发".into()
                                })
                                .on_click(cx.listener(|ui, _, _, cx| {
                                    ui.error = None;
                                    ui.tunnel_error = None;
                                    ui.sync_tunnel_session();
                                    ui.tunnels_visible = true;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(online && !frame.demo && !is_local, |bar| {
                        let btn = Button::new("sftp")
                            .debug_selector(|| format!("sftp-{}", self.active.unwrap_or_default()))
                            .xsmall()
                            .label(if self.files.is_some() {
                                "收起 SFTP"
                            } else {
                                "SFTP"
                            });
                        let btn = if self.files.is_some() {
                            btn.primary()
                        } else {
                            btn
                        };
                        bar.child(btn.on_click(cx.listener(|ui, _, w, cx| ui.toggle_files(w, cx))))
                    })
                    .when(!online && !frame.demo && !is_local, |bar| {
                        bar.child(
                            Button::new("reconnect")
                                .xsmall()
                                .primary()
                                .label("重新核对并连接")
                                .on_click(cx.listener(|ui, _, _, cx| {
                                    ui.submit(Request::New, "返回连接表单…", cx)
                                })),
                        )
                    })
                    .when(!frame.demo && !is_local && self.book.quick, |header| {
                        header.child(
                            Button::new("quick-favorite")
                                .debug_selector(|| "quick-favorite".into())
                                .xsmall()
                                .label("收藏主机")
                                .on_click(cx.listener(|ui, _, window, cx| {
                                    ui.error = ui.save_host(true, cx).err();
                                    ui.focus.focus(window);
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        Button::new("disconnect")
                            .debug_selector(|| "disconnect".into())
                            .xsmall()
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
                    .min_h_0()
                    .flex()
                    .child(self.terminal_workspace(focus, view, cx))
                    .when(self.snippets_visible, |row| {
                        row.child(self.snippet_drawer(cx))
                    })
                    .when(self.monitor_visible, |row| {
                        row.child(self.monitor_drawer(cx))
                    })
                    .when(self.ai_visible, |row| row.child(self.ai_drawer(cx)))
                    .when(self.files.is_some(), |row| row.child(self.file_panel(cx))),
            )
            .child(self.history_bar(frame, cx))
    }

    fn terminal_workspace(
        &self,
        focus: FocusHandle,
        view: Entity<Self>,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(split) = self.split else {
            return div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .child(self.active_pane(focus, view, cx));
        };
        let container = div().flex_1().min_w_0().min_h_0().flex();
        let container = if split.axis == SplitAxis::Horizontal {
            container.flex_row()
        } else {
            container.flex_col()
        };
        let divider = if split.axis == SplitAxis::Horizontal {
            div()
                .w(px(1.))
                .h_full()
                .flex_shrink_0()
                .bg(rgb(theme::p().border))
        } else {
            div()
                .h(px(1.))
                .w_full()
                .flex_shrink_0()
                .bg(rgb(theme::p().border))
        };
        let first_el = self.split_slot(split.first, focus.clone(), view.clone(), cx);
        let second_el = self.split_slot(split.second, focus, view, cx);
        container.child(first_el).child(divider).child(second_el)
    }

    fn split_slot(
        &self,
        id: SessionId,
        focus: FocusHandle,
        view: Entity<Self>,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_active = self.active == Some(id);
        let tab = self.tabs.iter().find(|t| t.id == id);
        let label = tab
            .map(|t| t.label().to_owned())
            .unwrap_or_else(|| format!("会话 {id}"));
        let online = tab.is_some_and(|t| t.online);
        let header = div()
            .id(("split-hdr", id as usize))
            .h(px(PANE_BAR))
            .flex_shrink_0()
            .px_3()
            .flex()
            .items_center()
            .justify_between()
            .bg(rgb(if is_active {
                theme::p().elevated
            } else {
                theme::p().chrome
            }))
            .border_b_1()
            .border_color(rgb(if is_active {
                theme::p().accent
            } else {
                theme::p().border_subtle
            }))
            .cursor_pointer()
            .on_click(cx.listener(move |ui, _, w, cx| ui.focus_split_pane(id, w, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(theme::dot(if online {
                        theme::p().success
                    } else {
                        theme::p().danger
                    }))
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_xs()
                            .font_weight(if is_active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(rgb(if is_active {
                                theme::p().text
                            } else {
                                theme::p().text_muted
                            }))
                            .truncate()
                            .child(format!("#{id} · {label}")),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(if is_active {
                        theme::p().accent_text
                    } else {
                        theme::p().text_dim
                    }))
                    .child(if is_active {
                        "当前焦点"
                    } else {
                        "点击切换"
                    }),
            );
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(if is_active {
                self.active_pane(focus, view, cx).into_any_element()
            } else {
                self.inactive_pane(id, view, cx).into_any_element()
            })
    }

    fn active_pane(&self, focus: FocusHandle, view: Entity<Self>, cx: &mut Context<Self>) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p(px(PAD))
            .overflow_hidden()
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
            .on_action(cx.listener(|ui, _: &FocusSearch, w, cx| {
                ui.search.update(cx, |f, cx| f.focus(w, cx));
                cx.stop_propagation();
            }))
            .on_scroll_wheel(cx.listener(|ui, ev: &ScrollWheelEvent, _, cx| {
                let y = f32::from(ev.delta.pixel_delta(px(ui.line())).y) / ui.line();
                if y != 0.0 {
                    ui.viewport(
                        protocol::View::Scroll((y.abs().round().max(1.) * y.signum()) as i16),
                        cx,
                    );
                }
            }))
            .debug_selector(|| "terminal-viewport".into())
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
                cx.listener(|ui, e: &MouseUpEvent, _, cx| ui.drag_selection(e.position, true, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|ui, e: &MouseUpEvent, _, cx| ui.drag_selection(e.position, true, cx)),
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
            )
    }

    fn inactive_pane(&self, id: SessionId, view: Entity<Self>, cx: &mut Context<Self>) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p(px(PAD))
            .overflow_hidden()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ui, _, w, cx| ui.focus_split_pane(id, w, cx)),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        view.update(cx, |ui, cx| {
                            if let Some(frame) = ui.split_frames.get(&id).cloned() {
                                ui.paint_screen(&frame, false, bounds, window, cx);
                            }
                        });
                    },
                )
                .size_full(),
            )
    }
}

impl EasyCatty {
    fn draw(
        &self,
        text: &str,
        origin: Point<Pixels>,
        style: Style,
        window: &mut Window,
        cx: &mut App,
    ) {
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
            px(self.font_size),
            &[run],
            text.is_ascii().then_some(px(self.cell())),
        );
        let _ = shaped.paint(origin, px(self.line()), window, cx);
    }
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
        Some(Bounds::new(
            self.point(bounds),
            size(px(self.cell()), px(self.line())),
        ))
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
    use super::{Key, Keystroke, KeywordKind, find_keyword_highlights, special_key};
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

    #[test]
    fn keyword_highlighter_matches_word_boundaries_case_insensitively() {
        let hits = find_keyword_highlights(
            "2026-12-29 [error] connection failed; warn: retry; status=READY info_ignore",
        );
        assert_eq!(
            hits,
            vec![
                (12, 17, KeywordKind::Danger),
                (30, 36, KeywordKind::Danger),
                (38, 42, KeywordKind::Warn),
                (44, 49, KeywordKind::Warn),
                (58, 63, KeywordKind::Success),
            ]
        );
    }
}
