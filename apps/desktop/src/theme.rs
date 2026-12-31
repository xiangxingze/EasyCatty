use gpui::{
    App, Div, FontWeight, Hsla, InteractiveElement, ParentElement, Stateful, Styled, div, px, rgb,
    rgba,
};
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
    canvas: 0x10141b,
    chrome: 0x161b24,
    sidebar: 0x151b25,
    surface: 0x1b222e,
    input_bg: 0x10151e,
    elevated: 0x252f3f,
    selected: 0x203656,
    border: 0x354256,
    border_subtle: 0x2a3444,
    text: 0xf5f7fa,
    text_muted: 0xb4bccb,
    text_dim: 0x95a3b9,
    accent: 0x2769dc,
    accent_hover: 0x3379ec,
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
    scrollbar: 0x10141b00,
    scrollbar_thumb: 0x6b768c66,
    scrollbar_thumb_hover: 0x8e9bb599,
};

const LIGHT: Palette = Palette {
    canvas: 0xffffff,
    chrome: 0xe9edf3,
    sidebar: 0xf4f6fa,
    surface: 0xffffff,
    input_bg: 0xffffff,
    elevated: 0xedf2f8,
    selected: 0xe2edff,
    border: 0xd4dbe5,
    border_subtle: 0xe1e6ee,
    text: 0x161d29,
    text_muted: 0x4b5a70,
    text_dim: 0x64748b,
    accent: 0x2563eb,
    accent_hover: 0x1d4ed8,
    accent_active: 0x1e40af,
    accent_text: 0x2563eb,
    accent_bg: 0x2563eb1a,
    accent_border: 0x2563eb55,
    success: 0x137641,
    success_text: 0x15803d,
    success_bg: 0x16a34a1a,
    success_border: 0x16a34a4d,
    info: 0x03689b,
    info_bg: 0x0284c71a,
    warn: 0x925400,
    warn_bg: 0xd977061a,
    danger: 0xdc2626,
    danger_bg: 0xdc262617,
    danger_border: 0xdc26264d,
    selection: 0x38bdf855,
    search_hit: 0xf59e0b66,
    secondary_hover: 0xd6dfec,
    secondary_active: 0xc8d3e4,
    scrollbar: 0xffffff00,
    scrollbar_thumb: 0x94a3b877,
    scrollbar_thumb_hover: 0x64748baa,
};

static LIGHT_MODE: AtomicBool = AtomicBool::new(true);

pub fn is_light() -> bool {
    LIGHT_MODE.load(Ordering::Relaxed)
}

pub fn p() -> &'static Palette {
    palette(is_light())
}

pub fn palette(light: bool) -> &'static Palette {
    if light { &LIGHT } else { &DARK }
}

fn preference_path() -> Option<std::path::PathBuf> {
    crate::library::Library::local_dir()
        .ok()
        .map(|d| d.join("theme"))
}

fn prefers_light(value: Option<&str>) -> bool {
    !value.is_some_and(|s| s.trim().eq_ignore_ascii_case("dark"))
}

pub fn load_preference() -> bool {
    let value = preference_path().and_then(|path| std::fs::read_to_string(path).ok());
    prefers_light(value.as_deref())
}

pub fn terminal_background() -> u32 {
    if is_light() {
        LIGHT.canvas
    } else {
        protocol::BACKGROUND
    }
}

// The host resolves ANSI colours for a dark canvas. Only adapt text on the
// default canvas; applications that paint their own background keep both colours.
pub fn light_terminal_ink(fg: u32) -> u32 {
    match fg {
        0xdce6f1 => LIGHT.text,
        0xffffff => 0x101828,
        0xf07886 | 0xff99a2 => 0xb42335,
        0x5edbb1 | 0x92ecc2 => 0x08734b,
        0xecc176 | 0xffdf9a => 0x935700,
        0x7bacff | 0x9fc4ff => 0x1d4ed8,
        0xc8a1ff | 0xd8baff => 0x7535b8,
        0x5ecbe1 | 0x88e6f1 => 0x006a7a,
        0x8295ad => 0x52627b,
        0x0000ff => 0x1d4ed8,
        _ => {
            let [_, r, g, b] = fg.to_be_bytes();
            let luma = (299 * r as u32 + 587 * g as u32 + 114 * b as u32) / 1000;
            if luma <= 108 {
                return fg;
            }
            let dim = |v: u8| (v as u32 * 108 / luma) as u8;
            u32::from_be_bytes([0, dim(r), dim(g), dim(b)])
        }
    }
}

pub fn set_light(light: bool, cx: &mut App) -> Result<(), &'static str> {
    let path = preference_path().ok_or("无法定位设置目录。")?;
    std::fs::write(path, if light { "light\n" } else { "dark\n" })
        .map_err(|_| "主题未保存，请检查目录权限。")?;
    LIGHT_MODE.store(light, Ordering::Relaxed);
    apply_current(cx);
    Ok(())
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
    theme.font_size = px(14.);
    theme.mono_font_family = MONO.into();
    theme.mono_font_size = px(13.);
    theme.radius = px(6.);
    theme.radius_lg = px(8.);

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
        .w(px(6.))
        .h(px(6.))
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
        .px(px(6.))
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

pub fn scrim() -> Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(if is_light() { 0x0f172a52 } else { 0x00000080 }))
        .text_color(rgb(p().text))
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

pub fn nav_item(
    id: &'static str,
    icon: &'static str,
    name: &'static str,
    active: bool,
) -> Stateful<Div> {
    let p = p();
    let fg = if active { p.accent_text } else { p.text_muted };
    div()
        .id(id)
        .h(px(36.))
        .px_3()
        .flex_shrink_0()
        .rounded_md()
        .flex()
        .items_center()
        .gap_3()
        .cursor_pointer()
        .bg(rgb(if active { p.selected } else { p.sidebar }))
        .hover(move |s| s.bg(rgb(if active { p.selected } else { p.elevated })))
        .text_size(px(14.))
        .text_color(rgb(fg))
        .child(crate::icons::icon(icon, 16., fg))
        .child(div().flex_1().child(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_is_light_unless_dark_was_selected() {
        for value in [None, Some(""), Some("light"), Some("invalid")] {
            assert!(prefers_light(value));
        }
        assert!(!prefers_light(Some(" DARK\r\n")));
    }
    #[test]
    fn terminal_ink_keeps_dark_text_and_adapts_bright_text() {
        assert_eq!(light_terminal_ink(0xdce6f1), LIGHT.text);
        assert_eq!(light_terminal_ink(0x112233), 0x112233);
        assert_ne!(light_terminal_ink(0xffff00), 0xffff00);
        assert_ne!(light_terminal_ink(0xffffff), LIGHT.canvas);
    }
}
