use super::*;
use protocol::{BACKGROUND, Direction, Input as Key, Style};
use std::ops::Range;

gpui::actions!(terminal, [SendTab, FocusSearch]);

const BAR: f32 = 30.;
const HEADER: f32 = 40.;
const PANE_BAR: f32 = 28.;
const PAD: f32 = 12.;

pub use protocol::{Split, SplitAxis};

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
        if self.settings.is_none() {
            self.focus.focus(w);
        }
        cx.notify();
    }
    pub fn split_other(&self) -> Option<SessionId> {
        self.split?.other(self.active?)
    }

    fn visible_split(&self) -> Option<Split> {
        let active = self.active?;
        self.split.filter(|pair| pair.other(active).is_some())
    }

    pub fn set_split(&mut self, pair: Option<Split>, cx: &mut Context<Self>) {
        if self.requests.try_send(Request::SetSplit(pair)).is_err() {
            self.error = Some("分屏布局未保存，请重试。");
        } else {
            self.split = pair;
            self.last_size = None;
            self.split_frames.clear();
            self.split_sizes.clear();
            self.error = None;
        }
        cx.notify();
    }

    pub fn start_split(&mut self, axis: SplitAxis, w: &mut Window, cx: &mut Context<Self>) {
        if !self.composition.is_empty() {
            return;
        }
        if let Some(pair) = self.visible_split() {
            self.set_split(Some(Split { axis, ..pair }), cx);
            return;
        }
        let Some(active) = self.live_id() else {
            return;
        };
        let mut others = self
            .tabs
            .iter()
            .filter(|t| t.id != active && t.online)
            .map(|t| t.id);
        match (others.next(), others.next()) {
            (None, _) => {
                self.submit(Request::Local, "正在创建本机分屏…", cx);
                if self.active.is_none() {
                    self.pending_split = Some((axis, active));
                }
            }
            (Some(other), None) => self.set_split(
                Some(Split {
                    axis,
                    first: active,
                    second: other,
                }),
                cx,
            ),
            _ => self.open_sessions(tabs::Picker::Split(axis), w, cx),
        }
    }

    pub fn swap_split(&mut self, cx: &mut Context<Self>) {
        if let Some(mut pair) = self.visible_split() {
            std::mem::swap(&mut pair.first, &mut pair.second);
            self.set_split(Some(pair), cx);
        }
    }

    pub fn focus_split_pane(&mut self, target: SessionId, w: &mut Window, cx: &mut Context<Self>) {
        if self.active == Some(target) {
            self.focus.focus(w);
            return;
        }
        self.switch(target, cx);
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
            self.error = None;
            cx.notify();
            return;
        }
        self.error = None;
        self.highlight = text.clone();
        self.viewport(protocol::View::Find { text, older }, cx);
    }
    pub fn reset_session_tools(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.transfer_view = false;
        self.find_visible = false;
        self.snippets_visible = false;
        self.monitor_visible = false;
        self.ai_visible = false;
        self.clear_ai_chat(cx);
        if self.ai.config.mode == ai::ExecMode::Automatic {
            self.ai.config.mode = self.ai.profiles.mode;
        }
        self.ai.prompt = ai::AiState::new_prompt(w, cx);
    }

    fn search_output(&mut self, visible: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !self.composition.is_empty() {
            return;
        }
        self.find_visible = visible;
        if visible {
            self.search.update(cx, |s, cx| s.focus(w, cx));
        } else {
            self.highlight.clear();
            self.focus.focus(w);
        }
        cx.notify();
    }

    fn history_bar(&self, frame: &Screen, width: f32, cx: &mut Context<Self>) -> Div {
        let p = theme::p();
        let mut bar = div()
            .flex()
            .flex_shrink_0()
            .h(px(BAR))
            .items_center()
            .gap_2()
            .px_3()
            .bg(rgb(p.sidebar))
            .border_t_1()
            .border_color(rgb(p.border_subtle))
            .text_size(px(12.))
            .text_color(rgb(p.text_muted));
        if self.find_visible {
            bar = bar
                .child(
                    div()
                        .w(px(230.))
                        .capture_key_down(cx.listener(|ui, e: &KeyDownEvent, w, cx| {
                            if e.keystroke.key == "escape" {
                                cx.stop_propagation();
                                ui.search_output(false, w, cx);
                            }
                        }))
                        .child(Input::new(&self.search).xsmall()),
                )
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
                    |d| d.child("未找到"),
                )
                .child(
                    Button::new("close-search")
                        .xsmall()
                        .ghost()
                        .label("关闭查找")
                        .on_click(cx.listener(|ui, _, w, cx| ui.search_output(false, w, cx))),
                );
            bar = bar.child(div().flex_1());
        } else {
            bar = bar.child(self.host_status(frame.demo, width >= 1080. && frame.offset == 0));
        }
        bar.when(frame.offset > 0, |d| {
            d.child(format!("回看 {} 行", frame.offset)).child(
                Button::new("tail")
                    .xsmall()
                    .ghost()
                    .label("回到底部")
                    .on_click(cx.listener(|ui, _, w, cx| {
                        ui.viewport(protocol::View::Bottom, cx);
                        ui.focus.focus(w)
                    })),
            )
        })
    }

    fn session_menu(&self, ssh: bool, demo: bool, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui_component::menu::{DropdownMenu, PopupMenuItem};
        let active = self.active;
        let online = self.current().is_some_and(|t| t.online);
        let logging = self.current().is_some_and(|t| t.log_file.is_some());
        let highlight = self.keyword_highlight;
        let quick = self.book.quick;
        let tunnels = self
            .tunnels
            .iter()
            .filter(|t| Some(t.session) == active)
            .count();
        let view = cx.weak_entity();
        Button::new("session-more")
            .ghost()
            .compact()
            .h(px(30.))
            .debug_selector(|| "session-more".into())
            .icon(icons::glyph("more"))
            .tooltip("更多会话操作")
            .dropdown_menu_with_anchor(Corner::TopRight, move |mut menu, _, _| {
                let item =
                    |label: SharedString,
                     action: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                        let view = view.clone();
                        PopupMenuItem::new(label).on_click(move |_, w, cx| {
                            let _ = view.update(cx, |ui, cx| {
                                if ui.active == active && ui.closing.is_none() {
                                    ui.focus.focus(w);
                                    action(ui, w, cx);
                                    cx.notify();
                                }
                            });
                        })
                    };
                menu = menu
                    .min_w(px(186.))
                    .item(item("查找输出    Ctrl+Shift+F".into(), |ui, w, cx| {
                        ui.search_output(true, w, cx)
                    }))
                    .item(item("放大字号".into(), |ui, w, cx| {
                        ui.zoom(1., w, cx);
                        ui.save_preferences(cx)
                    }))
                    .item(item("缩小字号".into(), |ui, w, cx| {
                        ui.zoom(-1., w, cx);
                        ui.save_preferences(cx)
                    }))
                    .separator();
                if online {
                    menu = menu.item(item("清屏".into(), |ui, _, cx| {
                        ui.viewport(protocol::View::Clear, cx)
                    }));
                }
                menu = menu.item(
                    item("关键词高亮".into(), |ui, _, cx| {
                        ui.keyword_highlight = !ui.keyword_highlight;
                        ui.save_preferences(cx);
                    })
                    .checked(highlight),
                );
                if online && !demo {
                    menu = menu.item(
                        item("记录会话日志".into(), |ui, _, cx| {
                            ui.toggle_session_log(cx)
                        })
                        .checked(logging),
                    );
                }
                if online && ssh {
                    menu = menu.item(item(
                        format!("端口转发（{tunnels}）").into(),
                        |ui, _, _| {
                            ui.tunnel_error = None;
                            ui.sync_tunnel_session();
                            ui.tunnels_visible = true;
                        },
                    ));
                }
                if ssh && quick {
                    menu = menu.item(item("收藏主机".into(), |ui, _, cx| {
                        ui.error = ui.save_host(true, cx).err()
                    }));
                }
                menu.item(item("终端设置".into(), |ui, w, cx| {
                    ui.open_settings(settings::Section::Terminal, w, cx)
                }))
                .separator()
                .item(item("结束会话…".into(), |ui, _, _| {
                    ui.closing = ui.active.map(tabs::Close::Tab)
                }))
            })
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
            || self.settings.is_some()
            || self.picker.is_some()
            || self.transfer_view
            || self.editor.is_some()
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
        let light = theme::is_light();
        for (i, (line, spans)) in frame.lines.iter().zip(&frame.spans).enumerate() {
            for span in spans {
                let origin = bounds.origin
                    + point(
                        px(span.col as f32 * self.cell()),
                        px(i as f32 * self.line()),
                    );
                let width = px(span.cells as f32 * self.cell());
                let mut style = span.style;
                if light && style.bg == BACKGROUND {
                    style.fg = if style.fg == BACKGROUND {
                        theme::terminal_background()
                    } else {
                        theme::light_terminal_ink(style.fg)
                    };
                }
                if style.bg != BACKGROUND {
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
                        rgb(style.fg),
                    ));
                }
                if let Some(text) = line.get(span.start as usize..span.end as usize) {
                    self.draw(text, origin, style, window, cx);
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
        let width = f32::from(viewport.width);
        // On narrow windows share the space between the two sidebars, without
        // changing the session's directory visibility, selection or width.
        let max_sidebar = width - 370.;
        let compact_ai = self.ai_visible && max_sidebar < 284. + ai::MIN_WIDTH;
        let show_files = self.files_visible() && !compact_ai;
        let drawer_w = if self.ai_visible {
            self.ai
                .panel_width(width, max_sidebar - if show_files { 284. } else { 0. })
        } else if self.snippets_visible {
            292.
        } else if self.monitor_visible {
            monitor::WIDTH
        } else {
            0.
        };
        let available = width - drawer_w;
        let files_w = if show_files {
            self.sidebar_width
                .unwrap_or_else(|| (available * 0.42).clamp(284., 700.))
                .clamp(284., (max_sidebar - drawer_w).max(284.))
        } else {
            0.
        };
        let body_w = (available - files_w).max(200.);
        let body_h = (f32::from(viewport.height) - BAR - HEADER - tabs::HEIGHT).max(120.);
        if let Some(split) = self.visible_split() {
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
        let online = self.current().is_some_and(|t| t.online);
        let p = theme::p();
        let ssh = self.current().is_some_and(|t| t.connection.is_some());
        let title = if let Some(c) = self.current().and_then(|t| t.connection.as_ref()) {
            format!("{}@{}:{}", c.target.user, c.target.host, c.target.port)
        } else if frame.demo {
            "离线演示".into()
        } else {
            "本地 Shell".into()
        };
        let compact = files_w > 0.
            || f32::from(viewport.width) < 1040.
            || self.selection.is_some()
            || self.visible_split().is_some();
        let tool = |id: &'static str, label: &'static str, selected: bool| {
            let icon = match id {
                "return-terminal" => "terminal",
                "sftp" => "folder",
                "snippets" => "code",
                "ai" | "analyze" => "sparkles",
                "split" | "monitor" => id,
                _ => "",
            };
            let mut b = Button::new(id).ghost().compact().h(px(30.));
            if !icon.is_empty() {
                b = b.icon(icons::glyph(icon));
            }
            if compact && matches!(id, "split" | "monitor" | "ai" | "snippets") {
                b = b.tooltip(label);
            } else {
                b = b.label(label);
            }
            if selected {
                b.bg(rgb(p.selected)).text_color(rgb(p.accent_text))
            } else {
                b
            }
        };
        let header = div()
            .flex()
            .items_center()
            .gap_1()
            .flex_shrink_0()
            .px_3()
            .bg(rgb(p.surface))
            .border_b_1()
            .border_color(rgb(p.border_subtle))
            .h(px(HEADER))
            .when(online && ssh, |d| {
                if self.transfer_view {
                    d.child(
                        tool("return-terminal", "返回终端", false)
                            .debug_selector(|| "return-terminal".into())
                            .on_click(cx.listener(|ui, _, w, cx| ui.toggle_transfer_view(w, cx))),
                    )
                } else {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .when(files_w > 0., |d| {
                                d.w(px(files_w - 26.)).flex_shrink_0().justify_between()
                            })
                            .child(
                                tool("sftp", "终端目录", false)
                                    .debug_selector(|| {
                                        format!("sftp-{}", self.active.unwrap_or_default())
                                    })
                                    .tooltip(if compact_ai {
                                        "收起助手，显示终端目录"
                                    } else {
                                        "展开或收起终端目录"
                                    })
                                    .on_click(cx.listener(move |ui, _, w, cx| {
                                        if compact_ai {
                                            ui.toggle_ai(w, cx);
                                            if ui.files_visible() {
                                                return;
                                            }
                                        }
                                        ui.toggle_files(w, cx)
                                    })),
                            )
                            .when(files_w > 0., |d| {
                                d.child(
                                    Button::new("file-transfer")
                                        .debug_selector(|| "file-transfer".into())
                                        .small()
                                        .ghost()
                                        .icon(icons::glyph("transfer"))
                                        .label("文件互传")
                                        .tooltip("并排打开终端和本机目录")
                                        .on_click(cx.listener(|ui, _, w, cx| {
                                            ui.toggle_transfer_view(w, cx)
                                        })),
                                )
                            }),
                    )
                }
            })
            .when(!online, |d| {
                d.child(theme::pill("已断开", p.danger, p.danger_bg))
            })
            .when(!ssh, |d| {
                d.child(icons::icon("terminal", 16., p.text_muted))
            })
            .when(ssh && online, |d| {
                d.child(div().mx_2().w(px(1.)).h(px(16.)).bg(rgb(p.border)))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .pl_1()
                    .text_size(px(13.))
                    .text_color(rgb(p.text_muted))
                    .child(title),
            )
            .when(self.transfer_view, |d| {
                d.child(
                    div()
                        .text_size(px(13.))
                        .text_color(rgb(p.text_muted))
                        .child("Ctrl / Shift 多选 · 拖到另一栏，或点击上传 / 下载"),
                )
            })
            .when(!self.transfer_view && self.selection.is_some(), |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(rgb(p.text_dim))
                        .child("已暂停 · Esc 返回"),
                )
                .when(
                    online && !frame.demo && !self.ai.busy && self.ai.queue.is_empty(),
                    |d| {
                        d.child(
                            tool("analyze", "分析选区", false)
                                .on_click(cx.listener(|ui, _, w, cx| ui.preview_selection(w, cx))),
                        )
                    },
                )
            })
            .when(!online && ssh, |d| {
                d.child(
                    Button::new("reconnect")
                        .small()
                        .primary()
                        .label("重新核对并连接")
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.drawer = Some(if ui.book.is_saved() {
                                Drawer::EditHost
                            } else {
                                Drawer::QuickConnect
                            });
                            ui.submit(Request::New, "返回连接表单…", cx)
                        })),
                )
            })
            .when(!self.transfer_view, |d| {
                d.when(online || self.visible_split().is_some(), |d| {
                    if let Some(split) = self.visible_split() {
                        let horizontal = split.axis == SplitAxis::Horizontal;
                        d.child(
                            tool(
                                "axis",
                                if horizontal {
                                    "改为上下"
                                } else {
                                    "改为左右"
                                },
                                false,
                            )
                            .on_click(cx.listener(
                                move |ui, _, w, cx| {
                                    ui.start_split(
                                        if horizontal {
                                            SplitAxis::Vertical
                                        } else {
                                            SplitAxis::Horizontal
                                        },
                                        w,
                                        cx,
                                    )
                                },
                            )),
                        )
                        .child(
                            tool("swap", "交换", false)
                                .on_click(cx.listener(|ui, _, _, cx| ui.swap_split(cx))),
                        )
                        .child(
                            tool("merge", "合并", false)
                                .on_click(cx.listener(|ui, _, _, cx| ui.set_split(None, cx))),
                        )
                    } else {
                        d.child(
                            tool("split", "分屏", false)
                                .tooltip("选择另一在线会话；没有其他在线会话时打开本机终端")
                                .on_click(cx.listener(|ui, _, w, cx| {
                                    ui.start_split(SplitAxis::Horizontal, w, cx)
                                })),
                        )
                    }
                })
                .when(online && !frame.demo, |d| {
                    d.child(
                        tool("monitor", "监控", self.monitor_visible)
                            .on_click(cx.listener(|ui, _, w, cx| ui.toggle_monitor(w, cx))),
                    )
                    .child(
                        tool("ai", "智能助手", self.ai_visible)
                            .debug_selector(|| "toggle-ai".into())
                            .on_click(cx.listener(|ui, _, w, cx| ui.toggle_ai(w, cx))),
                    )
                })
                .when(online, |d| {
                    d.child(
                        tool("snippets", "片段", self.snippets_visible).on_click(cx.listener(
                            |ui, _, w, cx| {
                                ui.snippets_visible = !ui.snippets_visible;
                                ui.monitor_visible = false;
                                ui.ai_visible = false;
                                ui.focus.focus(w);
                                cx.notify();
                            },
                        )),
                    )
                })
                .child(div().mx_1().w(px(1.)).h(px(16.)).bg(rgb(p.border)))
                .child(self.session_menu(ssh, frame.demo, cx))
            });
        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::terminal_background()))
            .text_color(rgb(p.text))
            .child(self.tab_bar(window, cx))
            .child(header);
        if self.transfer_view {
            return root
                .when_some(self.error, |d, e| d.child(theme::alert(e)))
                .child(self.file_panel(f32::from(viewport.width), cx))
                .when_some(
                    self.jobs.iter().rev().find(|job| {
                        Some(job.session) == self.active || job.plan.options.peer == self.active
                    }),
                    |d, job| {
                        use protocol::files::State;
                        let status = match job.state {
                            State::Done => "已完成",
                            State::Failed(_) if transfers::is_conflict(job) => {
                                "同名待处理，打开队列选择覆盖或保留"
                            }
                            State::Failed(e) => e.message(),
                            State::Queued => "排队中",
                            State::Running => "传输中",
                            State::Paused => "已暂停",
                            State::Skipped => "已跳过",
                            State::Canceling => "正在取消",
                            State::Committing => "正在提交",
                        };
                        d.child(
                            div()
                                .h(px(BAR))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .px_3()
                                .gap_2()
                                .bg(rgb(p.chrome))
                                .child(icons::icon("transfer", 14., p.text_muted))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(if transfers::is_conflict(job) {
                                            p.warn
                                        } else if matches!(job.state, State::Failed(_)) {
                                            p.danger
                                        } else {
                                            p.text_muted
                                        }))
                                        .flex_1()
                                        .truncate()
                                        .child(format!(
                                            "最近传输 · {} · {} · {}",
                                            job.plan.name,
                                            status,
                                            theme::format_bytes(job.bytes)
                                        )),
                                )
                                .child(
                                    Button::new("show-jobs")
                                        .xsmall()
                                        .ghost()
                                        .label("查看队列")
                                        .on_click(cx.listener(|ui, _, _, cx| {
                                            ui.queue_visible = true;
                                            ui.error = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                    },
                );
        }
        let focus = self.focus.clone();
        let view = cx.entity();
        root.child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .when(files_w > 0., |row| {
                    row.child(
                        div()
                            .debug_selector(|| "remote-sidebar".into())
                            .w(px(files_w - files::DIVIDER))
                            .flex_shrink_0()
                            .min_h_0()
                            .flex()
                            .child(self.file_panel(files_w, cx)),
                    )
                    .child(self.file_divider(available, cx))
                })
                .child(self.terminal_workspace(focus, view, cx))
                .when(self.snippets_visible, |row| {
                    row.child(self.snippet_drawer(cx))
                })
                .when(self.monitor_visible, |row| {
                    row.child(self.monitor_drawer(cx))
                })
                .when(self.ai_visible, |row| {
                    row.child(self.ai_drawer(drawer_w, window, cx))
                }),
        )
        .child(if let Some(error) = self.error {
            div()
                .flex()
                .items_center()
                .px_3()
                .gap_3()
                .bg(rgb(p.surface))
                .h(px(BAR))
                .flex_shrink_0()
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .text_color(rgb(p.danger))
                        .child(error),
                )
                .child(
                    Button::new("dismiss-error")
                        .xsmall()
                        .ghost()
                        .label("关闭")
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.error = None;
                            cx.notify();
                        })),
                )
        } else {
            self.history_bar(frame, width, cx)
        })
    }

    fn terminal_workspace(
        &self,
        focus: FocusHandle,
        view: Entity<Self>,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(split) = self.visible_split() else {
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
            .map(|t| self.tab_name(t))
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
                            .font_family(crate::theme::MONO)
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
                ui.search_output(true, w, cx);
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
        let mut face = font(crate::theme::MONO);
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
