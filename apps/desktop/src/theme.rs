use gpui::{App, Div, FontWeight, Hsla, ParentElement, Styled, div, px, rgb, rgba};
use gpui_component::{Theme, ThemeMode};
use std::sync::atomic::{AtomicBool, Ordering};

pub const MONO: &str = if cfg!(windows) {
    "Consolas"
} else if cfg!(target_os = "macos") {
    "Menlo"
} else {
    "DejaVu Sans Mono"
};

pub struct Palette {
    pub canvas: u32,
    pub chrome: u32,
    pub sidebar: u32,
    pub surface: u32,
    pub input_bg: u32,
    pub elevated: u32,
    pub selected: u32,
    pub border: u32,
    pub border_subtle: u32,
    pub text: u32,
    pub text_muted: u32,
    pub text_dim: u32,
    pub accent: u32,
    pub accent_hover: u32,
    pub accent_active: u32,
    pub accent_text: u32,
    pub accent_bg: u32,
    pub accent_border: u32,
    pub success: u32,
    pub success_text: u32,
    pub success_bg: u32,
    pub success_border: u32,
    pub info: u32,
    pub info_bg: u32,
    pub warn: u32,
    pub warn_bg: u32,
    pub danger: u32,
    pub danger_bg: u32,
    pub danger_border: u32,
    pub selection: u32,
    pub search_hit: u32,
    secondary_hover: u32,
    secondary_active: u32,
    scrollbar: u32,
    scrollbar_thumb: u32,
    scrollbar_thumb_hover: u32,
}

const DARK: Palette = Palette {
    canvas: 0x1c1f26,
    chrome: 0x252932,
    sidebar: 0x232730,
    surface: 0x282c36,
    input_bg: 0x181b22,
    elevated: 0x323745,
    selected: 0x2b3c58,
    border: 0x414859,
    border_subtle: 0x343a48,
    text: 0xf5f7fa,
    text_muted: 0xb4bccb,
    text_dim: 0x858fa3,
    accent: 0x3b82f6,
    accent_hover: 0x60a5fa,
    accent_active: 0x2563eb,
    accent_text: 0x74b3ff,
    accent_bg: 0x3b82f62b,
    accent_border: 0x60a5fa66,
    success: 0x22c55e,
    success_text: 0x5eead4,
    success_bg: 0x10b9812b,
    success_border: 0x34d3995c,
    info: 0x38bdf8,
    info_bg: 0x38bdf826,
    warn: 0xfbbf24,
    warn_bg: 0xf59e0b26,
    danger: 0xf87171,
    danger_bg: 0xef444426,
    danger_border: 0xf871715c,
    selection: 0x38bdf855,
    search_hit: 0xf59e0b66,
    secondary_hover: 0x3c4252,
    secondary_active: 0x464d60,
    scrollbar: 0x1c1f2600,
    scrollbar_thumb: 0x6b768c66,
    scrollbar_thumb_hover: 0x8e9bb599,
};

const LIGHT: Palette = Palette {
    canvas: 0xf4f6fa,
    chrome: 0xe8edf5,
    sidebar: 0xedf1f7,
    surface: 0xffffff,
    input_bg: 0xffffff,
    elevated: 0xe2e8f2,
    selected: 0xdbeafe,
    border: 0xc5d0e2,
    border_subtle: 0xdbe2ee,
    text: 0x161d29,
    text_muted: 0x4b5a70,
    text_dim: 0x78869b,
    accent: 0x2563eb,
    accent_hover: 0x1d4ed8,
    accent_active: 0x1e40af,
    accent_text: 0x2563eb,
    accent_bg: 0x2563eb1a,
    accent_border: 0x2563eb55,
    success: 0x16a34a,
    success_text: 0x15803d,
    success_bg: 0x16a34a1a,
    success_border: 0x16a34a4d,
    info: 0x0284c7,
    info_bg: 0x0284c71a,
    warn: 0xd97706,
    warn_bg: 0xd977061a,
    danger: 0xdc2626,
    danger_bg: 0xdc262617,
    danger_border: 0xdc26264d,
    selection: 0x38bdf855,
    search_hit: 0xf59e0b66,
    secondary_hover: 0xd6dfec,
    secondary_active: 0xc8d3e4,
    scrollbar: 0xf4f6fa00,
    scrollbar_thumb: 0x94a3b877,
    scrollbar_thumb_hover: 0x64748baa,
};

static LIGHT_MODE: AtomicBool = AtomicBool::new(false);

pub fn is_light() -> bool {
    LIGHT_MODE.load(Ordering::Relaxed)
}

pub fn p() -> &'static Palette {
    if is_light() { &LIGHT } else { &DARK }
}

fn preference_path() -> Option<std::path::PathBuf> {
    crate::library::Library::local_dir()
        .ok()
        .map(|d| d.join("theme"))
}

pub fn load_preference() -> bool {
    preference_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("light"))
}

pub fn set_light(light: bool, cx: &mut App) {
    LIGHT_MODE.store(light, Ordering::Relaxed);
    if let Some(path) = preference_path() {
        let _ = std::fs::write(path, if light { "light\n" } else { "dark\n" });
    }
    apply_current(cx);
}

pub fn toggle(cx: &mut App) {
    set_light(!is_light(), cx);
}

fn hsla(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn hsla_a(hex: u32) -> Hsla {
    rgba(hex).into()
}

pub fn apply(cx: &mut App) {
    LIGHT_MODE.store(load_preference(), Ordering::Relaxed);
    apply_current(cx);
}

fn apply_current(cx: &mut App) {
    let light = is_light();
    let p = p();
    Theme::change(
        if light {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        },
        None,
        cx,
    );
    let theme = Theme::global_mut(cx);
    if cfg!(windows) {
        theme.font_family = "Microsoft YaHei UI".into();
    }
    theme.font_size = px(13.5);
    theme.mono_font_family = MONO.into();
    theme.mono_font_size = px(13.);
    theme.radius = px(7.);
    theme.radius_lg = px(10.);

    let c = &mut theme.colors;
    c.background = hsla(p.input_bg);
    c.foreground = hsla(p.text);
    c.border = hsla(p.border);
    c.input = hsla(p.border);
    c.ring = hsla(p.accent);
    c.muted = hsla(p.sidebar);
    c.muted_foreground = hsla(p.text_muted);
    c.accent = hsla(p.elevated);
    c.accent_foreground = hsla(p.text);
    c.primary = hsla(p.accent);
    c.primary_hover = hsla(p.accent_hover);
    c.primary_active = hsla(p.accent_active);
    c.primary_foreground = hsla(0xffffff);
    c.secondary = hsla(p.elevated);
    c.secondary_hover = hsla(p.secondary_hover);
    c.secondary_active = hsla(p.secondary_active);
    c.secondary_foreground = hsla(p.text);
    c.danger = hsla(0xdc4c4c);
    c.danger_hover = hsla(0xef5b5b);
    c.danger_active = hsla(0xc23b3b);
    c.danger_foreground = hsla(0xfff5f5);
    c.caret = hsla(p.accent_text);
    c.selection = hsla_a(0x3b82f644);
    c.scrollbar = hsla_a(p.scrollbar);
    c.scrollbar_thumb = hsla_a(p.scrollbar_thumb);
    c.scrollbar_thumb_hover = hsla_a(p.scrollbar_thumb_hover);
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
    let p = p();
    div()
        .px(px(7.))
        .py(px(2.))
        .rounded_md()
        .text_xs()
        .bg(rgb(p.elevated))
        .border_1()
        .border_color(rgb(p.border_subtle))
        .text_color(rgb(fg))
        .child(label.into())
}

pub fn alert(message: &'static str) -> Div {
    let p = p();
    div()
        .px_3()
        .py_2()
        .rounded_lg()
        .bg(rgba(p.danger_bg))
        .border_1()
        .border_color(rgba(p.danger_border))
        .text_sm()
        .text_color(rgb(p.danger))
        .child(message)
}

pub fn section_label(label: &'static str) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(p().text_dim))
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
    let p = p();
    div()
        .p_3()
        .rounded_xl()
        .bg(rgb(p.canvas))
        .border_1()
        .border_color(rgb(p.border_subtle))
        .flex()
        .flex_col()
        .gap_3()
}

pub fn card_chrome(width: f32) -> Div {
    let p = p();
    div()
        .w(px(width))
        .p_5()
        .rounded_xl()
        .border_1()
        .border_color(rgb(p.border))
        .bg(rgb(p.surface))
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
