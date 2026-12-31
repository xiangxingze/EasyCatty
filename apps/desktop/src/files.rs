use super::*;
use protocol::files::{Browse, Folder, Problem, Side, child};
use std::path::Path;

pub const WIDTH: f32 = 368.;

pub struct Pane {
    path: Entity<InputState>,
    new_name: Entity<InputState>,
    folder: Option<Folder>,
    pending: Option<u64>,
    error: Option<&'static str>,
}

impl Pane {
    fn new(side: Side, w: &mut Window, cx: &mut Context<EasyCatty>) -> Self {
        let hint = match side {
            Side::Local => "输入本机绝对路径",
            Side::Remote => "输入远程目录",
        };
        let field = |hint: &'static str, w: &mut Window, cx: &mut Context<EasyCatty>| {
            cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder(hint)
                    .validate(|s, _| s.len() <= 4096 && !s.chars().any(char::is_control))
            })
        };
        let path = field(hint, w, cx);
        cx.subscribe(
            &path,
            move |ui, _, e: &gpui_component::input::InputEvent, cx| {
                if matches!(e, gpui_component::input::InputEvent::PressEnter { .. }) {
                    ui.browse(side, None, false, cx);
                }
            },
        )
        .detach();
        Self {
            path,
            new_name: field("新文件夹名称", w, cx),
            folder: None,
            pending: None,
            error: None,
        }
    }
}

fn parent(side: Side, path: &str) -> String {
    match side {
        Side::Remote => path
            .trim_end_matches('/')
            .rsplit_once('/')
            .map(|p| p.0)
            .filter(|p| !p.is_empty())
            .unwrap_or("/")
            .to_owned(),
        Side::Local => Path::new(path)
            .parent()
            .and_then(Path::to_str)
            .unwrap_or(path)
            .to_owned(),
    }
}

impl EasyCatty {
    pub fn toggle_files(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.files.take().is_none()
            && self
                .current()
                .is_some_and(|t| t.connection.is_some() && t.online)
        {
            self.files = Some([
                Pane::new(Side::Local, w, cx),
                Pane::new(Side::Remote, w, cx),
            ]);
            self.browse(Side::Remote, Some(".".into()), false, cx);
        }
        self.focus.focus(w);
        cx.notify();
    }

    pub fn browse(
        &mut self,
        side: Side,
        path: Option<String>,
        create: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.live_id() else { return };
        let Some(panes) = &mut self.files else { return };
        let pane = &mut panes[side as usize];
        if pane.pending.is_some() {
            return;
        }
        let path = path.unwrap_or_else(|| pane.path.read(cx).value().to_string());
        if create
            && pane
                .folder
                .as_ref()
                .is_none_or(|folder| folder.path != path)
        {
            pane.error = Some("先打开目标目录，再新建文件夹。");
            cx.notify();
            return;
        }
        self.browse_ticket += 1;
        let ticket = self.browse_ticket;
        let create = create.then(|| pane.new_name.read(cx).value().to_string());
        let req = Browse {
            side,
            path,
            ticket,
            create,
        };
        if self.requests.try_send(Request::Browse(id, req)).is_ok() {
            pane.pending = Some(ticket);
            pane.error = None;
        } else {
            pane.error = Some("请求未发出，请重试。")
        }
        cx.notify();
    }

    pub fn folder_result(
        &mut self,
        id: SessionId,
        ticket: u64,
        side: Side,
        result: Result<Folder, Problem>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active != Some(id) {
            return;
        }
        let Some(panes) = &mut self.files else { return };
        let pane = &mut panes[side as usize];
        if pane.pending != Some(ticket) {
            return;
        }
        pane.pending = None;
        match result {
            Ok(folder) => {
                pane.path
                    .update(cx, |f, cx| f.set_value(folder.path.clone(), w, cx));
                pane.new_name.update(cx, |f, cx| f.set_value("", w, cx));
                pane.folder = Some(folder);
            }
            Err(problem) => {
                pane.error = Some(problem.message());
                pane.folder = None;
            }
        }
        cx.notify();
    }

    pub fn propose(&mut self, from: Side, name: String, cx: &mut Context<Self>) {
        let Some(id) = self.live_id() else { return };
        let Some([local, remote]) = &self.files else {
            return;
        };
        let ready = |p: &Pane| {
            p.folder
                .as_ref()
                .filter(|f| p.pending.is_none() && p.path.read(cx).value().as_ref() == f.path)
                .map(|f| f.path.clone())
        };
        self.error = None;
        if let (Some(local), Some(remote)) = (ready(local), ready(remote)) {
            self.proposed = Some((
                id,
                protocol::files::Plan {
                    from,
                    local,
                    remote,
                    name,
                },
                false,
            ));
        } else {
            self.error = Some("请先在两栏打开目录并确认路径。");
        }
        cx.notify();
    }

    pub fn file_panel(&self, cx: &mut Context<Self>) -> Div {
        let panes = self.files.as_ref().unwrap();
        let mut root = div()
            .w(px(WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap_2()
            .p_2()
            .bg(rgb(theme::p().chrome))
            .border_l_1()
            .border_color(rgb(theme::p().border_subtle));
        // Companion SFTP sidebar: Remote explorer on top, Local folder below.
        for side in [Side::Remote, Side::Local] {
            let index = side as usize;
            let pane = &panes[index];
            let up = pane.folder.as_ref().map(|f| parent(side, &f.path));
            let (title, badge_fg, badge_bg) = if side == Side::Local {
                ("本机", theme::p().info, theme::p().info_bg)
            } else {
                ("远程", theme::p().accent_text, theme::p().accent_bg)
            };
            let mut panel =
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .p_2()
                    .gap_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .bg(rgb(theme::p().surface))
                    .text_xs()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(theme::pill(title, badge_fg, badge_bg))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .debug_selector(|| format!("path-{index}"))
                                    .child(Input::new(&pane.path).xsmall()),
                            )
                            .child(
                                Button::new(("go", index))
                                    .debug_selector(|| format!("go-{index}"))
                                    .xsmall()
                                    .label("打开")
                                    .on_click(cx.listener(move |ui, _, _, cx| {
                                        ui.browse(side, None, false, cx)
                                    })),
                            )
                            .when_some(up, |b, path| {
                                b.child(
                                    Button::new(("up", index))
                                        .xsmall()
                                        .ghost()
                                        .label("上级")
                                        .on_click(cx.listener(move |ui, _, _, cx| {
                                            ui.browse(side, Some(path.clone()), false, cx)
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&pane.new_name).xsmall()),
                            )
                            .child(
                                Button::new(("mkdir", index))
                                    .xsmall()
                                    .ghost()
                                    .label("新建文件夹")
                                    .on_click(cx.listener(move |ui, _, _, cx| {
                                        ui.browse(side, None, true, cx)
                                    })),
                            ),
                    );
            panel = if pane.pending.is_some() {
                panel.child(
                    div()
                        .py_4()
                        .text_color(rgb(theme::p().text_muted))
                        .child("正在读取目录…"),
                )
            } else if let Some(error) = pane.error {
                panel.child(theme::alert(error))
            } else if let Some(folder) = &pane.folder {
                let count = folder.entries.len();
                if count == 0 {
                    panel.debug_selector(|| format!("empty-{index}")).child(
                        div()
                            .py_4()
                            .text_color(rgb(theme::p().text_dim))
                            .child("没有可显示的普通文件或文件夹。"),
                    )
                } else {
                    panel.child(
                        uniform_list(
                            ("directory", index),
                            count,
                            cx.processor(move |ui, range: std::ops::Range<usize>, _, cx| {
                                range
                                    .filter_map(|i| {
                                        let folder = ui.files.as_ref()?[index].folder.as_ref()?;
                                        let entry = folder.entries.get(i)?;
                                        let row = div()
                                            .id(("entry", i + index * 2000))
                                            .debug_selector(|| format!("file-{index}-{i}"))
                                            .flex()
                                            .items_center()
                                            .px_2()
                                            .gap_2()
                                            .h(px(28.))
                                            .rounded_md()
                                            .hover(|s| s.bg(rgb(theme::p().elevated)))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(if entry.dir {
                                                        theme::p().accent_text
                                                    } else {
                                                        theme::p().text_dim
                                                    }))
                                                    .child(if entry.dir { "▸" } else { "·" }),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_color(rgb(if entry.dir {
                                                        theme::p().text
                                                    } else {
                                                        theme::p().text_muted
                                                    }))
                                                    .child(entry.name.clone()),
                                            );
                                        Some(if entry.dir {
                                            let path = child(side, &folder.path, &entry.name);
                                            row.cursor_pointer()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(rgb(theme::p().accent_text))
                                                        .child("目录 ›"),
                                                )
                                                .on_click(cx.listener(move |ui, _, _, cx| {
                                                    ui.browse(side, Some(path.clone()), false, cx)
                                                }))
                                        } else {
                                            let name = entry.name.clone();
                                            let editable = side == Side::Remote
                                                && entry.size <= editor::MAX_EDIT_BYTES;
                                            let edit_path = editable
                                                .then(|| child(Side::Remote, &folder.path, &name));
                                            row.child(
                                                div()
                                                    .font_family(crate::theme::MONO)
                                                    .text_xs()
                                                    .text_color(rgb(theme::p().text_dim))
                                                    .child(theme::format_bytes(entry.size)),
                                            )
                                            .when_some(edit_path, |r, path| {
                                                r.child(
                                                    div()
                                                        .id(("edit-file", i))
                                                        .px(px(6.))
                                                        .py(px(1.))
                                                        .rounded_full()
                                                        .bg(rgba(theme::p().accent_bg))
                                                        .text_color(rgb(theme::p().accent_text))
                                                        .cursor_pointer()
                                                        .hover(|s| s.opacity(0.85))
                                                        .child("编辑")
                                                        .on_click(cx.listener(
                                                            move |ui, _, w, cx| {
                                                                cx.stop_propagation();
                                                                ui.open_remote_editor(
                                                                    path.clone(),
                                                                    w,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                            })
                                            .cursor_pointer()
                                            .child(theme::pill(
                                                if side == Side::Local {
                                                    "上传"
                                                } else {
                                                    "下载"
                                                },
                                                theme::p().info,
                                                theme::p().info_bg,
                                            ))
                                            .on_click(
                                                cx.listener(move |ui, _, _, cx| {
                                                    ui.propose(side, name.clone(), cx)
                                                }),
                                            )
                                        })
                                    })
                                    .collect()
                            }),
                        )
                        .flex_1()
                        .min_h_0(),
                    )
                }
            } else {
                panel.child(
                    div()
                        .py_4()
                        .text_color(rgb(theme::p().text_dim))
                        .child("输入目录路径后点“打开”。"),
                )
            };
            root = root.child(panel);
        }
        root
    }
}
