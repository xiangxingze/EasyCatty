use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Appearance,
    Terminal,
    Model,
    Backup,
}

#[derive(Serialize, Deserialize)]
pub struct Preferences {
    pub font_size: f32,
    pub highlight: bool,
    pub list: bool,
    #[serde(default = "enabled")]
    pub auto_files: bool,
    #[serde(default = "enabled")]
    pub follow_directory: bool,
}

fn enabled() -> bool {
    true
}

impl Preferences {
    pub fn load() -> Self {
        let defaults = Self {
            font_size: 16.,
            highlight: true,
            list: false,
            auto_files: true,
            follow_directory: true,
        };
        if cfg!(test) {
            return defaults;
        }
        let mut prefs: Self = library::Library::local_dir()
            .ok()
            .and_then(|dir| std::fs::read(dir.join("workspace.json")).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(defaults);
        prefs.font_size = prefs.font_size.clamp(10., 30.);
        prefs
    }
}

impl EasyCatty {
    pub fn save_preferences(&mut self, cx: &mut Context<Self>) {
        let prefs = Preferences {
            font_size: self.font_size,
            highlight: self.keyword_highlight,
            list: self.book.compact,
            auto_files: self.auto_files,
            follow_directory: self.follow_directory,
        };
        self.error = library::Library::local_dir()
            .and_then(|dir| {
                let bytes = serde_json::to_vec(&prefs).map_err(|_| "无法生成工作区配置。")?;
                std::fs::write(dir.join("workspace.json"), bytes)
                    .map_err(|_| "本次已生效，工作区配置未能写入磁盘。")
            })
            .err();
        cx.notify();
    }

    pub fn open_settings(&mut self, section: Section, w: &mut Window, cx: &mut Context<Self>) {
        if !self.composition.is_empty() {
            return;
        }
        self.settings_focus = w.focused(cx);
        self.settings = Some(section);
        self.error = None;
        self.discard_model = false;
        cx.notify();
    }

    pub fn close_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.ai.model_dirty(cx) {
            self.settings = Some(Section::Model);
            self.discard_model = true;
            cx.notify();
            return;
        }
        self.leave_settings(w, cx);
    }

    fn leave_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.discard_model = false;
        self.settings = None;
        self.error = None;
        self.reset_model_draft(w, cx);
        if let Some(handle) = self.settings_focus.take() {
            handle.focus(w);
        } else {
            self.restore_focus(w, cx);
        }
        cx.notify();
    }

    pub fn reset_model_draft(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.discard_model = false;
        self.ai.invalidate_probe(true);
        self.ai.format = self.ai.config.format;
        self.ai.api_key = ai::AiState::new_api_key(w, cx);
        self.ai.base_url.update(cx, |s, cx| {
            s.set_value(self.ai.config.base_url.clone(), w, cx)
        });
        self.ai
            .model
            .update(cx, |s, cx| s.set_value(self.ai.config.model.clone(), w, cx));
        cx.notify();
    }

    fn appearance_settings(&self, cx: &mut Context<Self>) -> Div {
        let p = theme::p();
        let mut themes = div().flex().gap_4();
        for light in [true, false] {
            let selected = theme::is_light() == light;
            let colors = theme::palette(light);
            themes =
                themes.child(
                    div()
                        .id(if light { "light" } else { "dark" })
                        .flex_1()
                        .cursor_pointer()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(if selected { p.accent } else { p.border }))
                        .overflow_hidden()
                        .hover(|s| s.border_color(rgb(p.accent)))
                        .child(
                            div()
                                .h(px(28.))
                                .bg(rgb(colors.chrome))
                                .flex()
                                .items_center()
                                .px_3()
                                .gap_2()
                                .child(icons::logo(18.))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(colors.text))
                                        .child("EasyCatty"),
                                ),
                        )
                        .child(
                            div()
                                .h(px(76.))
                                .flex()
                                .bg(rgb(colors.canvas))
                                .child(
                                    div().w(px(72.)).p_2().bg(rgb(colors.sidebar)).child(
                                        div().h(px(18.)).rounded_sm().bg(rgb(colors.selected)),
                                    ),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .p_3()
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(72.))
                                                .h(px(6.))
                                                .rounded_sm()
                                                .bg(rgb(colors.text)),
                                        )
                                        .child(div().h(px(4.)).rounded_sm().bg(rgb(colors.border)))
                                        .child(
                                            div()
                                                .w(px(52.))
                                                .h(px(4.))
                                                .rounded_sm()
                                                .bg(rgb(colors.text_dim)),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .p_3()
                                .flex()
                                .gap_2()
                                .items_center()
                                .bg(rgb(p.surface))
                                .child(icons::icon(
                                    if light { "sun" } else { "moon" },
                                    16.,
                                    p.text_muted,
                                ))
                                .child(if light { "浅色" } else { "深色" })
                                .when(selected, |d| {
                                    d.child(icons::icon("check", 16., p.accent_text))
                                }),
                        )
                        .on_click(cx.listener(move |ui, _, _, cx| {
                            ui.error = theme::set_light(light, cx).err();
                            cx.notify();
                        })),
                );
        }
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(theme::section_label("界面主题"))
            .child(themes)
            .child(
                setting("主机库视图", "主机库切换视图时也会记住选择。").child(
                    Button::new("layout")
                        .small()
                        .label(if self.book.compact {
                            "列表视图"
                        } else {
                            "网格视图"
                        })
                        .on_click(cx.listener(|ui, _, _, cx| ui.toggle_host_layout(cx))),
                ),
            )
    }

    fn terminal_settings(&self, cx: &mut Context<Self>) -> Div {
        let mut content = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .rounded_lg()
                    .bg(rgb(theme::terminal_background()))
                    .p_4()
                    .font_family(crate::theme::MONO)
                    .text_size(px(self.font_size))
                    .text_color(rgb(theme::p().text))
                    .child("PS C:\\> hostname")
                    .child(
                        div()
                            .text_color(rgb(if self.keyword_highlight {
                                theme::p().success_text
                            } else {
                                theme::p().text
                            }))
                            .child("READY  workstation"),
                    ),
            )
            .child(
                setting("终端字号", "所有会话共用，范围 10–30 px。")
                    .child(
                        Button::new("smaller")
                            .small()
                            .label("−")
                            .on_click(cx.listener(|ui, _, w, cx| {
                                ui.zoom(-1., w, cx);
                                ui.save_preferences(cx)
                            })),
                    )
                    .child(format!("{} px", self.font_size))
                    .child(
                        Button::new("larger")
                            .small()
                            .label("＋")
                            .on_click(cx.listener(|ui, _, w, cx| {
                                ui.zoom(1., w, cx);
                                ui.save_preferences(cx)
                            })),
                    ),
            )
            .child(
                setting("关键词高亮", "区分错误、警告和成功提示。").child(
                    Button::new("highlight")
                        .small()
                        .label(if self.keyword_highlight {
                            "已开启"
                        } else {
                            "已关闭"
                        })
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.keyword_highlight = !ui.keyword_highlight;
                            ui.save_preferences(cx)
                        })),
                ),
            )
            .child(theme::section_label("SSH 工作区"))
            .child(
                setting(
                    "连接后展开终端目录",
                    "新会话左侧显示服务器目录，右侧保留可输入的终端。",
                )
                .child(
                    gpui_component::checkbox::Checkbox::new("auto-files")
                        .checked(self.auto_files)
                        .label("自动展开")
                        .on_click(cx.listener(|ui, checked, _, cx| {
                            ui.auto_files = *checked;
                            ui.save_preferences(cx);
                        })),
                ),
            )
            .child(
                setting(
                    "跟随终端目录",
                    "识别 user@host:路径 格式的提示符。无法识别时保留当前目录，不向终端发送命令。",
                )
                .child(
                    gpui_component::checkbox::Checkbox::new("follow-dir")
                        .checked(self.follow_directory)
                        .label("自动跟随")
                        .on_click(cx.listener(|ui, checked, _, cx| {
                            ui.follow_directory = *checked;
                            ui.save_preferences(cx);
                        })),
                ),
            )
            .child(theme::section_label("终端快捷键"));
        for (name, key) in [
            ("查找输出", "Ctrl + Shift + F"),
            ("复制选区", "Ctrl + Shift + C"),
            ("粘贴（多行先预览）", "Ctrl + V / Ctrl + Shift + V"),
        ] {
            content = content.child(
                div().flex().justify_between().child(name).child(
                    div()
                        .font_family(crate::theme::MONO)
                        .text_color(rgb(theme::p().text_muted))
                        .child(key),
                ),
            );
        }
        content
    }

    pub fn settings_panel(&self, section: Section, cx: &mut Context<Self>) -> Div {
        let p = theme::p();
        let mut rail = div()
            .w(px(208.))
            .flex_shrink_0()
            .bg(rgb(p.sidebar))
            .border_r_1()
            .border_color(rgb(p.border_subtle))
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .p_3()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("设置"),
            );
        let mut title = "";
        for (id, icon, label, item) in [
            ("appearance", "sun", "外观", Section::Appearance),
            ("terminal", "terminal", "终端与快捷键", Section::Terminal),
            ("model", "sparkles", "模型与数据", Section::Model),
            ("backup", "shield", "备份与诊断", Section::Backup),
        ] {
            if item == section {
                title = label;
            }
            rail = rail.child(theme::nav_item(id, icon, label, item == section).on_click(
                cx.listener(move |ui, _, _, cx| {
                    ui.discard_model = false;
                    ui.settings = Some(item);
                    ui.error = None;
                    cx.notify();
                }),
            ));
        }
        let content = match section {
            Section::Appearance => self.appearance_settings(cx),
            Section::Terminal => self.terminal_settings(cx),
            Section::Model => self.model_settings(cx),
            Section::Backup => self.maintenance(cx),
        };
        div()
            .size_full()
            .flex()
            .text_size(px(14.))
            .child(rail)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(60.))
                            .flex_shrink_0()
                            .px_6()
                            .border_b_1()
                            .border_color(rgb(p.border_subtle))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                Button::new("settings-close")
                                    .small()
                                    .h(px(32.))
                                    .label("返回工作区")
                                    .tooltip("返回原工作区")
                                    .on_click(cx.listener(|ui, _, w, cx| ui.close_settings(w, cx))),
                            ),
                    )
                    .when(self.discard_model, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .px_6()
                                .py_2()
                                .bg(rgba(p.warn_bg))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_sm()
                                        .child("模型接口尚未保存。可先保存接口，或放弃本次编辑。"),
                                )
                                .child(
                                    Button::new("keep-model")
                                        .small()
                                        .label("继续编辑")
                                        .on_click(cx.listener(|ui, _, _, cx| {
                                            ui.discard_model = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("discard-model")
                                        .small()
                                        .label("放弃并返回")
                                        .on_click(
                                            cx.listener(|ui, _, w, cx| ui.leave_settings(w, cx)),
                                        ),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id(("settings-scroll", section as usize))
                            .when(section == Section::Model, |d| d.bg(rgb(p.sidebar)))
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p_6()
                            .child(
                                div()
                                    .max_w(px(880.))
                                    .mx_auto()
                                    .flex()
                                    .flex_col()
                                    .gap_3()
                                    .when_some(self.error, |d, e| d.child(theme::alert(e)))
                                    .child(content),
                            ),
                    ),
            )
    }
}

pub fn setting(title: &'static str, detail: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .py_3()
        .border_b_1()
        .border_color(rgb(theme::p().border_subtle))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(theme::p().text_muted))
                        .child(detail),
                ),
        )
}
