//! Composer attachments are drafts. Only a deliberate send can reach the model.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::Read;

pub(super) struct Picture {
    pub name: String,
    pub url: String,
}

impl Picture {
    pub(super) fn attach(url: &str, format: ApiFormat, message: &mut serde_json::Value) {
        use serde_json::json;
        let text = message["content"].take();
        message["content"] = match format {
            ApiFormat::Responses => {
                json!([{"type":"input_text","text":text},{"type":"input_image","image_url":url}])
            }
            ApiFormat::ChatCompletions => {
                json!([{"type":"text","text":text},{"type":"image_url","image_url":{"url":url}}])
            }
        };
    }
}

enum Attachment {
    Text(String),
    Image(Picture),
}

fn read_attachment(path: PathBuf, image: bool) -> Result<Attachment, &'static str> {
    let max = if image { 2 * 1024 * 1024 } else { 64 * 1024 };
    let name = path
        .file_name()
        .ok_or("无效文件名")?
        .to_string_lossy()
        .into_owned();
    if !path.is_file() {
        return Err("请选择普通文件。");
    }
    let mut data = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(max + 1).read_to_end(&mut data))
        .map_err(|_| "无法读取所选文件。")?;
    if data.len() as u64 > max || data.is_empty() {
        return Err("请选择非空文件，文本不超过 64 KiB，图片不超过 2 MiB。");
    }
    if image {
        let mime = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            "png"
        } else if data.starts_with(b"\xff\xd8\xff") {
            "jpeg"
        } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
            "webp"
        } else {
            return Err("请选择 PNG、JPEG 或 WebP 图片。");
        };
        return Ok(Attachment::Image(Picture {
            name,
            url: format!("data:image/{mime};base64,{}", STANDARD.encode(data)),
        }));
    }
    let text = std::str::from_utf8(&data)
        .ok()
        .filter(|s| !s.contains('\0'))
        .ok_or("只支持 UTF-8 文本或 Markdown 笔记。")?;
    Ok(Attachment::Text(format!(
        "[{} · 仅作参考]\n{}",
        name,
        redact_sensitive(text)
    )))
}

impl EasyCatty {
    fn append_context(&mut self, text: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.ai.prompt.update(cx, |input, cx| {
            let current = input.value();
            let sep = if current.is_empty() || current.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            input.set_value(format!("{current}{sep}{text}\n"), w, cx);
            input.focus(w, cx);
        });
        cx.notify();
    }

    fn pick_context(
        &mut self,
        title: &'static str,
        image: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.live_id() else { return };
        let generation = self.ai.run_id;
        let pick = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(title.into()),
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = match pick.await {
                Ok(Ok(Some(mut paths))) if !paths.is_empty() => {
                    let path = paths.remove(0);
                    cx.background_spawn(async move { read_attachment(path, image) })
                        .await
                }
                Ok(Ok(_)) => return,
                _ => Err("无法打开文件选择器。"),
            };
            let _ = this.update_in(cx, |ui, w, cx| {
                if ui.live_id() != Some(id) || generation != ui.ai.run_id {
                    return;
                }
                ui.ai.error = None;
                match result {
                    Ok(Attachment::Text(text)) => ui.append_context(&text, w, cx),
                    Ok(Attachment::Image(img)) => ui.ai.picture = Some(img),
                    Err(err) => ui.ai.error = Some(err.into()),
                }
                ui.restore_focus(w, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn agent_context_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        Button::new("add-context")
            .debug_selector(|| "agent-context".into())
            .small()
            .ghost()
            .flex_shrink_0()
            .icon(icons::glyph("plus"))
            .text_color(rgb(theme::p().text_muted))
            .tooltip("添加上下文")
            .dropdown_menu_with_anchor(Corner::BottomLeft, move |menu, w, cx| {
                let Some(entity) = view.upgrade() else {
                    return menu;
                };
                let ui = entity.read(cx);
                let id = ui.live_id();
                let generation = ui.ai.run_id;
                let selection = ui.selection.is_some();
                let selected = ui.selected_agent_files(cx);
                let mut menu = menu.min_w(px(174.)).label("上下文");
                for (label, icon, prompt) in [
                    ("文件", "file", "选择本机文本文件"),
                    ("图片", "image", "选择图片"),
                    ("提及笔记", "edit", "选择文本或 Markdown 笔记"),
                ] {
                    let view = view.clone();
                    menu = menu.item(PopupMenuItem::new(label).icon(icons::glyph(icon)).on_click(
                        move |_, w, cx| {
                            let _ = view.update(cx, |ui, cx| {
                                if ui.live_id() == id && ui.ai.run_id == generation {
                                    ui.pick_context(prompt, icon == "image", w, cx)
                                }
                            });
                        },
                    ));
                }
                for (is_host, label, icon) in
                    [(true, "提及主机", "server"), (false, "快捷命令", "code")]
                {
                    let view = view.clone();
                    menu = menu.submenu_with_icon(
                        Some(icons::glyph(icon)),
                        label,
                        w,
                        cx,
                        move |mut sub, _, cx| {
                            let Some(entity) = view.upgrade() else {
                                return sub;
                            };
                            let ui = entity.read(cx);
                            sub = sub.min_w(px(208.)).max_h(px(286.)).scrollable(true);
                            let items: Vec<_> = if is_host {
                                ui.book
                                    .hosts_slice()
                                    .iter()
                                    .map(|h| {
                                        (
                                            format!(
                                                "{} · {}:{}",
                                                h.name, h.target.host, h.target.port
                                            ),
                                            format!(
                                                "主机参考：{} ({}:{})，不切换执行目标",
                                                h.name, h.target.host, h.target.port
                                            ),
                                        )
                                    })
                                    .collect()
                            } else {
                                ui.book
                                    .snippets
                                    .iter()
                                    .map(|s| {
                                        (
                                            s.name.clone(),
                                            format!(
                                                "快捷命令 · {}：\n{}",
                                                s.name,
                                                redact_sensitive(&s.command)
                                            ),
                                        )
                                    })
                                    .collect()
                            };
                            if items.is_empty() {
                                return sub.label(if is_host {
                                    "主机库中还没有主机"
                                } else {
                                    "还没有保存快捷命令"
                                });
                            }
                            for (name, text) in items {
                                let view = view.clone();
                                sub =
                                    sub.item(PopupMenuItem::new(name).on_click(move |_, w, cx| {
                                        let _ = view.update(cx, |ui, cx| {
                                            if ui.live_id() == id && ui.ai.run_id == generation {
                                                ui.append_context(&text, w, cx)
                                            }
                                        });
                                    }));
                            }
                            sub
                        },
                    );
                }
                if selected > 0 {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            div()
                                .debug_selector(|| "context-files".into())
                                .child(format!("终端目录已选项 ({selected})"))
                        })
                        .icon(icons::glyph("folder"))
                        .on_click(move |_, w, cx| {
                            let _ = view.update(cx, |ui, cx| {
                                if ui.live_id() == id && ui.ai.run_id == generation {
                                    ui.reference_selected_files(w, cx)
                                }
                            });
                        }),
                    );
                }
                if selection {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new("终端选区")
                            .icon(icons::glyph("terminal"))
                            .on_click(move |_, w, cx| {
                                let _ = view.update(cx, |ui, cx| {
                                    if ui.live_id() == id && ui.ai.run_id == generation {
                                        ui.preview_selection(w, cx)
                                    }
                                });
                            }),
                    );
                }
                menu
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{ApiFormat, Attachment, Picture, read_attachment};
    #[test]
    fn attachment_limits_redaction_and_image_formats() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.md");
        std::fs::write(&path, "sample\nAPI_KEY=test-secret\n").unwrap();
        let Attachment::Text(value) = read_attachment(path.clone(), false).unwrap() else {
            panic!()
        };
        assert!(value.contains("sample") && !value.contains("test-secret"));
        assert!(read_attachment(path.clone(), true).is_err());
        std::fs::write(&path, vec![b'a'; 65537]).unwrap();
        assert!(read_attachment(path, false).is_err());
        for format in [ApiFormat::Responses, ApiFormat::ChatCompletions] {
            let mut message = serde_json::json!({"role":"user","content":"describe"});
            Picture::attach("data:image/png;base64,YQ==", format, &mut message);
            assert_eq!(message["content"][0]["text"], "describe");
            let image = &message["content"][1];
            if format == ApiFormat::Responses {
                assert_eq!(image["type"], "input_image");
                assert!(image["image_url"].is_string());
            } else {
                assert_eq!(image["type"], "image_url");
                assert!(image["image_url"]["url"].is_string());
            }
        }
    }
}
