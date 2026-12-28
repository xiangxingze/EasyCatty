use gpui::{App, Div, FontWeight, Hsla, ParentElement, Styled, div, px, rgb, rgba};
use gpui_component::{Theme, ThemeMode};

pub const CANVAS: u32 = protocol::BACKGROUND;
pub const CHROME: u32 = 0x0d1623;
pub const SIDEBAR: u32 = 0x0f1927;
pub const SURFACE: u32 = 0x131f30;
pub const ELEVATED: u32 = 0x18273b;
pub const SELECTED: u32 = 0x1c354c;
pub const BORDER: u32 = 0x24364d;
pub const BORDER_SUBTLE: u32 = 0x1a283b;

pub const TEXT: u32 = 0xe6eef8;
pub const TEXT_MUTED: u32 = 0x95abc4;
pub const TEXT_DIM: u32 = 0x6b829c;

pub const ACCENT: u32 = 0x2dd4bf;
pub const ACCENT_TEXT: u32 = 0x5eead4;
pub const ACCENT_BG: u32 = 0x2dd4bf1c;
pub const ACCENT_BORDER: u32 = 0x2dd4bf48;

pub const INFO: u32 = 0x7cc4fa;
pub const INFO_BG: u32 = 0x60a5fa1c;

pub const WARN: u32 = 0xfbbf24;
pub const WARN_BG: u32 = 0xfbbf241c;

pub const DANGER: u32 = 0xf87171;
pub const DANGER_BG: u32 = 0xf871711a;
pub const DANGER_BORDER: u32 = 0xf871714d;

pub const SELECTION: u32 = 0x38bdf855;
pub const SEARCH_HIT: u32 = 0xfbbf2466;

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
    c.primary_active = hsla(0x14b8a6);
    c.primary_foreground = hsla(0x06131c);
    c.secondary = hsla(ELEVATED);
    c.secondary_hover = hsla(0x21354f);
    c.secondary_active = hsla(0x294160);
    c.secondary_foreground = hsla(TEXT);
    c.danger = hsla(0xdc4c4c);
    c.danger_hover = hsla(0xef5b5b);
    c.danger_active = hsla(0xc23b3b);
    c.danger_foreground = hsla(0xfff5f5);
    c.caret = hsla(ACCENT_TEXT);
    c.selection = hsla_a(0x2dd4bf40);
    c.scrollbar = hsla_a(0x0b121d00);
    c.scrollbar_thumb = hsla_a(0x4a648066);
    c.scrollbar_thumb_hover = hsla_a(0x6485a899);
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
