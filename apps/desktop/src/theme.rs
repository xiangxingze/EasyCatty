use gpui::{App, Div, FontWeight, Hsla, ParentElement, Styled, div, px, rgb, rgba};
use gpui_component::{Theme, ThemeMode};

pub const CANVAS: u32 = 0x1c1f26;
pub const CHROME: u32 = 0x252932;
pub const SIDEBAR: u32 = 0x232730;
pub const SURFACE: u32 = 0x282c36;
pub const INPUT_BG: u32 = 0x181b22;
pub const ELEVATED: u32 = 0x323745;
pub const SELECTED: u32 = 0x2b3c58;
pub const BORDER: u32 = 0x414859;
pub const BORDER_SUBTLE: u32 = 0x343a48;

pub const TEXT: u32 = 0xf5f7fa;
pub const TEXT_MUTED: u32 = 0xb4bccb;
pub const TEXT_DIM: u32 = 0x858fa3;

pub const ACCENT: u32 = 0x3b82f6;
pub const ACCENT_HOVER: u32 = 0x60a5fa;
pub const ACCENT_ACTIVE: u32 = 0x2563eb;
pub const ACCENT_TEXT: u32 = 0x74b3ff;
pub const ACCENT_BG: u32 = 0x3b82f62b;
pub const ACCENT_BORDER: u32 = 0x60a5fa66;

pub const SUCCESS: u32 = 0x22c55e;
pub const SUCCESS_TEXT: u32 = 0x5eead4;
pub const SUCCESS_BG: u32 = 0x10b9812b;
pub const SUCCESS_BORDER: u32 = 0x34d3995c;

pub const INFO: u32 = 0x38bdf8;
pub const INFO_BG: u32 = 0x38bdf826;

pub const WARN: u32 = 0xfbbf24;
pub const WARN_BG: u32 = 0xf59e0b26;

pub const DANGER: u32 = 0xf87171;
pub const DANGER_BG: u32 = 0xef444426;
pub const DANGER_BORDER: u32 = 0xf871715c;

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
    theme.font_size = px(13.5);
    theme.mono_font_family = "Consolas".into();
    theme.mono_font_size = px(13.);
    theme.radius = px(7.);
    theme.radius_lg = px(10.);

    let c = &mut theme.colors;
    c.background = hsla(INPUT_BG);
    c.foreground = hsla(TEXT);
    c.border = hsla(BORDER);
    c.input = hsla(BORDER);
    c.ring = hsla(ACCENT);
    c.muted = hsla(SIDEBAR);
    c.muted_foreground = hsla(TEXT_MUTED);
    c.accent = hsla(ELEVATED);
    c.accent_foreground = hsla(TEXT);
    c.primary = hsla(ACCENT);
    c.primary_hover = hsla(ACCENT_HOVER);
    c.primary_active = hsla(ACCENT_ACTIVE);
    c.primary_foreground = hsla(0xffffff);
    c.secondary = hsla(ELEVATED);
    c.secondary_hover = hsla(0x3c4252);
    c.secondary_active = hsla(0x464d60);
    c.secondary_foreground = hsla(TEXT);
    c.danger = hsla(0xdc4c4c);
    c.danger_hover = hsla(0xef5b5b);
    c.danger_active = hsla(0xc23b3b);
    c.danger_foreground = hsla(0xfff5f5);
    c.caret = hsla(ACCENT_TEXT);
    c.selection = hsla_a(0x3b82f644);
    c.scrollbar = hsla_a(0x1c1f2600);
    c.scrollbar_thumb = hsla_a(0x6b768c66);
    c.scrollbar_thumb_hover = hsla_a(0x8e9bb599);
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
        .px(px(7.))
        .py(px(2.))
        .rounded_md()
        .text_xs()
        .bg(rgb(ELEVATED))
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

/// Deterministic vivid badge palette (fg, bg_rgba, border_rgba) for host cards.
pub fn badge_tone(seed: &str) -> (u32, u32, u32) {
    const TONES: [(u32, u32, u32); 5] = [
        (0xffffff, 0x2563ebff, 0x60a5fa80), // blue
        (0xffffff, 0x059669ff, 0x34d39980), // emerald
        (0xffffff, 0xea580cff, 0xfb923c80), // orange
        (0xffffff, 0x7c3aedff, 0xa78bfa80), // violet
        (0xffffff, 0x0284c7ff, 0x38bdf880), // sky
    ];
    let hash = seed.bytes().fold(0usize, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(b as usize)
    });
    TONES[hash % TONES.len()]
}

pub fn section_card() -> Div {
    div()
        .p_3()
        .rounded_xl()
        .bg(rgb(CANVAS))
        .border_1()
        .border_color(rgb(BORDER_SUBTLE))
        .flex()
        .flex_col()
        .gap_3()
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
