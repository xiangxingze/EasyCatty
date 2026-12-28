use gpui::{App, Div, FontWeight, Hsla, ParentElement, Styled, div, px, rgb, rgba};
use gpui_component::{Theme, ThemeMode};

pub const CANVAS: u32 = 0x090c10;
pub const CHROME: u32 = 0x0d1117;
pub const SIDEBAR: u32 = 0x0b0f15;
pub const SURFACE: u32 = 0x11161f;
pub const ELEVATED: u32 = 0x18202c;
pub const SELECTED: u32 = 0x132629;
pub const BORDER: u32 = 0x263142;
pub const BORDER_SUBTLE: u32 = 0x1a222f;

pub const TEXT: u32 = 0xf0f4f8;
pub const TEXT_MUTED: u32 = 0x8c9bad;
pub const TEXT_DIM: u32 = 0x5d6c7e;

pub const ACCENT: u32 = 0x10b981;
pub const ACCENT_TEXT: u32 = 0x34d399;
pub const ACCENT_BG: u32 = 0x10b9811c;
pub const ACCENT_BORDER: u32 = 0x10b98152;

pub const INFO: u32 = 0x60a5fa;
pub const INFO_BG: u32 = 0x3b82f61c;

pub const WARN: u32 = 0xf59e0b;
pub const WARN_BG: u32 = 0xf59e0b1c;

pub const DANGER: u32 = 0xf87171;
pub const DANGER_BG: u32 = 0xef44441a;
pub const DANGER_BORDER: u32 = 0xef44444d;

pub const SELECTION: u32 = 0x38bdf855;
pub const SEARCH_HIT: u32 = 0xf59e0b66;

fn hsla(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn hsla_a(hex: u32) -> Hsla {
    rgba(hex).into()
}

pub fn apply(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    let theme = Theme::global_mut(cx);
    theme.font_family = "Microsoft YaHei UI".into();
    theme.font_size = px(14.);
    theme.mono_font_family = "Consolas".into();
    theme.mono_font_size = px(13.);
    theme.radius = px(6.);
    theme.radius_lg = px(10.);

    let c = &mut theme.colors;
    c.background = hsla(CANVAS);
    c.foreground = hsla(TEXT);
    c.border = hsla(BORDER);
    c.input = hsla(BORDER);
    c.ring = hsla(ACCENT);
    c.muted = hsla(SIDEBAR);
    c.muted_foreground = hsla(TEXT_MUTED);
    c.accent = hsla(ELEVATED);
    c.accent_foreground = hsla(TEXT);
    c.primary = hsla(ACCENT);
    c.primary_hover = hsla(ACCENT_TEXT);
    c.primary_active = hsla(0x059669);
    c.primary_foreground = hsla(0x04130e);
    c.secondary = hsla(ELEVATED);
    c.secondary_hover = hsla(0x202a3a);
    c.secondary_active = hsla(0x283447);
    c.secondary_foreground = hsla(TEXT);
    c.danger = hsla(0xdc4c4c);
    c.danger_hover = hsla(0xef5b5b);
    c.danger_active = hsla(0xc23b3b);
    c.danger_foreground = hsla(0xfff5f5);
    c.caret = hsla(ACCENT_TEXT);
    c.selection = hsla_a(0x10b98140);
    c.scrollbar = hsla_a(0x090c1000);
    c.scrollbar_thumb = hsla_a(0x4b5b7066);
    c.scrollbar_thumb_hover = hsla_a(0x697d9699);
}

pub fn dot(color: u32) -> Div {
    div()
        .w(px(7.))
        .h(px(7.))
        .rounded_full()
        .flex_shrink_0()
        .bg(rgb(color))
}

pub fn pill(label: impl Into<gpui::SharedString>, fg: u32, bg: u32) -> Div {
    div()
        .px_2()
        .py(px(2.))
        .rounded_full()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(fg))
        .bg(rgba(bg))
        .child(label.into())
}

pub fn chip(label: impl Into<gpui::SharedString>, fg: u32) -> Div {
    div()
        .px(px(6.))
        .py(px(1.))
        .rounded_sm()
        .text_xs()
        .bg(rgb(CANVAS))
        .border_1()
        .border_color(rgb(BORDER_SUBTLE))
        .text_color(rgb(fg))
        .child(label.into())
}

pub fn alert(message: &'static str) -> Div {
    div()
        .px_3()
        .py_2()
        .rounded_lg()
        .bg(rgba(DANGER_BG))
        .border_1()
        .border_color(rgba(DANGER_BORDER))
        .text_sm()
        .text_color(rgb(DANGER))
        .child(message)
}

pub fn divider() -> Div {
    div().h(px(1.)).w_full().bg(rgb(BORDER_SUBTLE))
}

pub fn section_label(label: &'static str) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT_DIM))
        .child(label)
}

pub fn monogram(name: &str) -> String {
    let mut chars = name.trim().chars().filter(|c| !c.is_whitespace());
    let first = chars.next().unwrap_or('S');
    let second = chars.next();
    match second {
        Some(c) if first.is_ascii() && c.is_ascii() => {
            format!("{}{}", first.to_ascii_uppercase(), c.to_ascii_uppercase())
        }
        _ => first.to_uppercase().collect(),
    }
}

pub fn card_chrome(width: f32) -> Div {
    div()
        .w(px(width))
        .p_5()
        .rounded_xl()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(SURFACE))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap_3()
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 100. {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
