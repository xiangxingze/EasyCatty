use super::*;
use gpui_component::text::{TextView, TextViewStyle};

#[derive(Clone, Debug)]
pub enum Part {
    Markdown(String),
    Code(String, String),
    Command(CommandSuggestion),
}

// Keep prose and examples in source order. Never turn a multi-line script into "a && b".
pub(super) fn parse(text: &str, suggestions: bool) -> Vec<Part> {
    let mut result = Vec::new();
    let mut lines = text.lines().peekable();
    while lines.peek().is_some() {
        let mut prose = String::new();
        while let Some(line) = lines.next_if(|l| !l.trim_start().starts_with("```")) {
            prose.push_str(line);
            prose.push('\n');
        }
        if !prose.trim().is_empty() {
            // Model text must not initiate external image fetches or create clickable URI actions.
            result.push(Part::Markdown(
                prose.trim().replace('<', "&lt;").replace('[', "&#91;"),
            ));
        }
        let Some(line) = lines.next() else { break };
        let lang = line.trim_start()[3..].trim();
        let mut code = Vec::new();
        while let Some(line) = lines.next_if(|l| l.trim() != "```") {
            code.push(line);
        }
        let closed = lines.next().is_some();
        if closed && suggestions && code.len() == 1 && shell_fence(lang) {
            let cmd = code[0].trim();
            let cmd = cmd.strip_prefix("$ ").unwrap_or(cmd);
            if !cmd.is_empty() && !cmd.starts_with('#') && !cmd.chars().any(char::is_control) {
                let (risk, reason) = classify_risk(cmd);
                result.push(Part::Command(CommandSuggestion {
                    command: cmd.to_owned(),
                    risk,
                    reason,
                }));
                continue;
            }
        }
        result.push(Part::Code(lang.to_owned(), code.join("\n")));
    }
    result
}

fn highlighted(code: &str, shell: bool) -> StyledText {
    let p = theme::p();
    let mut spans = Vec::new();
    let mut offset = 0;
    for line in code.split_inclusive('\n') {
        let text = line.trim();
        let start = offset + line.len() - line.trim_start().len();
        offset += line.len();
        if text.is_empty() {
            continue;
        }
        let (len, color) = if text.starts_with('#') || text.starts_with("//") {
            (text.len(), p.text_dim)
        } else if shell {
            (text.split_whitespace().next().unwrap().len(), p.accent_text)
        } else if let Some(i) = text.find([':', '=']) {
            (i, p.accent_text)
        } else {
            continue;
        };
        if len > 0 {
            spans.push((
                start..start + len,
                HighlightStyle {
                    color: Some(rgb(color).into()),
                    ..Default::default()
                },
            ));
        }
    }
    StyledText::new(code.to_owned()).with_highlights(spans)
}

impl EasyCatty {
    pub(super) fn copy_reply(id: String, text: String) -> impl IntoElement {
        Button::new(SharedString::from(id.clone()))
            .xsmall()
            .ghost()
            .debug_selector(move || id.clone().into())
            .icon(icons::glyph("copy"))
            .tooltip("复制")
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
            })
    }

    pub(super) fn ai_reply(
        &self,
        idx: usize,
        text: &str,
        parts: &[Part],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = theme::p();
        let mut body = div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(13.))
            .line_height(px(20.));
        if parts.is_empty() {
            return body.child(text.to_owned());
        }
        for (i, part) in parts.iter().enumerate() {
            let id = format!("reply-{idx}-{i}");
            body = match part {
                Part::Markdown(s) => body.child(
                    TextView::markdown(SharedString::from(id), s.clone(), w, cx)
                        .style(
                            TextViewStyle::default()
                                .paragraph_gap(rems(0.45))
                                .heading_font_size(|level, _| {
                                    px(if level < 3 { 16. } else { 14. })
                                }),
                        )
                        .selectable(true),
                ),
                Part::Command(cmd) => body.child(self.ai_command_card(id, cmd, cx)),
                Part::Code(lang, code) => body.child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(p.surface))
                        .border_1()
                        .border_color(rgb(p.border_subtle))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .text_xs()
                                .text_color(rgb(p.text_dim))
                                .child(div().min_w_0().flex_1().truncate().child(
                                    if lang.is_empty() {
                                        "代码".to_owned()
                                    } else {
                                        lang.clone()
                                    },
                                ))
                                .child(Self::copy_reply(format!("copy-{id}"), code.clone())),
                        )
                        .child(
                            div()
                                .font_family(crate::theme::MONO)
                                .text_xs()
                                .child(highlighted(code, shell_fence(lang))),
                        ),
                ),
            };
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::{Part, parse};
    #[test]
    fn only_complete_single_line_shell_examples_are_runnable() {
        let parts = parse(
            "**示例**\n```bash\npwd\n```\n```sh\nls\npwd\n```\n```\npwd\n```\n```sh\nls",
            true,
        );
        assert!(
            matches!(&parts[..],[Part::Markdown(_),Part::Command(_),Part::Code(_,s),Part::Code(..),Part::Code(..)] if s=="ls\npwd")
        );
        let parts = parse("![图](https://example.invalid/x) <img src='x'>", true);
        assert!(
            matches!(&parts[..],[Part::Markdown(s)] if !s.contains("![") && !s.contains("<img"))
        );
    }
}
