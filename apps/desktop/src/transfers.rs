use super::*;
use protocol::files::{Conflict, Plan, Problem, Side, State, Transfer};

pub(super) fn is_conflict(t: &Transfer) -> bool {
    matches!(
        t.state,
        State::Failed(Problem::Exists | Problem::FolderExists)
    ) && !t.resumable
}

fn type_mismatch(job: &Transfer) -> bool {
    job.state == State::Failed(Problem::FolderExists) && (!job.plan.dir || job.plan.options.merge)
}

fn same_route(a: &Transfer, b: &Transfer) -> bool {
    a.session == b.session
        && a.target == b.target
        && a.plan.from == b.plan.from
        && a.plan.options.peer == b.plan.options.peer
        && a.plan.local == b.plan.local
        && a.plan.remote == b.plan.remote
}

// Never replace a directory tree wholesale. Only merge when the user confirms replacement.
pub(super) fn choose_policy(plans: &mut [Plan], choice: Conflict) {
    for plan in plans {
        let was_replace = plan.options.conflict == Conflict::Replace;
        plan.options.conflict = choice;
        if choice == Conflict::Replace || was_replace {
            plan.options.merge = choice == Conflict::Replace && plan.dir;
        }
    }
}

impl EasyCatty {
    pub fn submit_transfer(&mut self, cx: &mut Context<Self>) {
        let Some((id, plans, overwrite)) = self.proposed.take() else {
            return;
        };
        self.error = if self.live_id() != Some(id) {
            Some("目标会话已变化，未发送任务。")
        } else if plans.iter().any(|plan| {
            plan.options
                .peer
                .is_some_and(|peer| self.receiver_path(peer, cx) != Some(plan.local.as_str()))
        }) {
            Some("接收会话或目录已变化，未发送任务。请重新选择接收位置。")
        } else if self.jobs.iter().filter(|job| job.state.active()).count() + plans.len() > 64 {
            Some("传输队列剩余位置不足，未发送任务，请稍后重试。")
        } else if let Ok(slots) = self.requests.try_reserve_many(plans.len()) {
            for (slot, plan) in slots.zip(plans) {
                slot.send(Request::Transfer(id, plan, overwrite));
            }
            None
        } else {
            Some("队列不可用，未发送任务。")
        };
        self.queue_visible = self.error.is_some() || self.queue_visible;
        cx.notify();
    }

    pub fn retry(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(job) = self.jobs.iter().find(|t| t.id == id) else {
            return;
        };
        let State::Failed(_) = job.state else {
            return;
        };
        let target = self.current().and_then(|t| t.connection.as_ref());
        if let Some(session) = self.live_id()
            && target.is_some_and(|c| c.target == job.target)
            && (session == job.session
                || !self.tabs.iter().any(|t| t.id == job.session && t.online))
        {
            self.error = None;
            let mut plan = job.plan.clone();
            if job.resumable {
                plan.options.resume = Some(id);
            }
            let conflict = is_conflict(job);
            // A conflict even with merge enabled indicates incompatible item types.
            let incompatible = type_mismatch(job);
            if conflict {
                choose_policy(
                    std::slice::from_mut(&mut plan),
                    if incompatible {
                        Conflict::KeepBoth
                    } else {
                        Conflict::Replace
                    },
                );
            }
            self.proposed = Some((session, vec![plan], conflict && !incompatible));
        } else {
            self.error = Some("请先切回任务原会话；若已断开，需重连相同主机、账号和指纹后重试。");
        }
        cx.notify();
    }

    pub(super) fn visible_jobs(&self) -> Vec<&Transfer> {
        let mut jobs: Vec<_> = self
            .jobs
            .iter()
            .rev()
            .filter(|job| {
                !is_conflict(job)
                    || !self.jobs.iter().any(|newer| {
                        newer.id > job.id
                            && same_route(newer, job)
                            && newer.plan.name == job.plan.name
                    })
            })
            .collect();
        jobs.sort_by_key(|job| {
            if job.state.active() {
                0
            } else if is_conflict(job) {
                1
            } else if matches!(job.state, State::Failed(_)) {
                2
            } else {
                3
            }
        });
        jobs
    }

    fn transfer_confirmation(&self, id: SessionId, plans: &[Plan], cx: &mut Context<Self>) -> Div {
        let plan = &plans[0];
        let p = theme::p();
        let peer = plan.options.peer;
        let upload = plan.from == Side::Local;
        let (verb, icon) = if peer.is_some() {
            ("发送", "transfer")
        } else if upload {
            ("上传", "upload")
        } else {
            ("下载", "download")
        };
        let endpoint = |id| {
            self.tabs
                .iter()
                .find(|t| t.id == id && t.online)
                .and_then(|t| t.connection.as_ref())
                .map(|c| format!("{}@{}:{}", c.target.user, c.target.host, c.target.port))
                .unwrap_or_else(|| "已断开".into())
        };
        let host = endpoint(id);
        let other = peer.map(endpoint).unwrap_or_else(|| "本机".to_string());
        let (source, dest) = if upload { (other, host) } else { (host, other) };
        let directories = |item: &Plan| {
            if upload {
                (item.local.clone(), item.remote.clone())
            } else {
                (item.remote.clone(), item.local.clone())
            }
        };
        let (from, to) = directories(plan);
        let same_source = plans.iter().all(|it| directories(it).0 == from);
        let same_dest = plans.iter().all(|it| directories(it).1 == to);
        let folders = plans.iter().filter(|it| it.dir).count();
        let replace = plan.options.conflict == Conflict::Replace;
        let resume = plan.options.resume.is_some();
        let route = |label: &'static str, name: String, path: &str| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .child(div().text_color(rgb(p.text_muted)).child(label))
                .child(
                    div()
                        .max_w(px(220.))
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(name),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(p.text_muted))
                        .child(path.to_string()),
                )
        };
        let mut panel =
            theme::card_chrome(620.)
                .max_w_full()
                .max_h(relative(1.))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(icons::icon(icon, 19., p.accent_text))
                        .child(
                            div()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("{verb} {} 项", plans.len())),
                        )
                        .child(div().flex_1())
                        .child(div().text_sm().text_color(rgb(p.text_muted)).child(
                            if folders == 0 {
                                format!("{} 个文件", plans.len())
                            } else {
                                format!("{} 个文件 · {folders} 个文件夹", plans.len() - folders)
                            },
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .py_2()
                        .border_t_1()
                        .border_color(rgb(p.border_subtle))
                        .child(route(
                            "从",
                            source,
                            if same_source { &from } else { "多个目录" },
                        ))
                        .child(route("到", dest, if same_dest { &to } else { "多个目录" })),
                )
                .child(
                    div()
                        .id("copy-paths")
                        .min_h_0()
                        .max_h(px(174.))
                        .overflow_y_scroll()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(p.border_subtle))
                        .bg(rgb(p.canvas))
                        .children(plans.iter().map(|item| {
                            let matching = self.existing_destination(id, item, cx);
                            let name = if same_source && same_dest {
                                item.name.clone()
                            } else {
                                let (src, dst) = directories(item);
                                if same_dest {
                                    format!("{} · {src}", item.name)
                                } else {
                                    format!("{} · {src} → {dst}", item.name)
                                }
                            };
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .px_3()
                                .h(px(32.))
                                .text_sm()
                                .child(icons::icon(
                                    if item.dir { "folder" } else { "file" },
                                    15.,
                                    if item.dir { p.info } else { p.text_muted },
                                ))
                                .child(div().min_w_0().flex_1().truncate().child(name))
                                .when_some(matching, |d, dir| {
                                    d.child(div().text_xs().text_color(rgb(p.warn)).child(
                                        if item.options.merge && dir && item.dir {
                                            "将合并"
                                        } else if item.options.conflict == Conflict::KeepBoth {
                                            "将重命名"
                                        } else if item.options.conflict == Conflict::Skip {
                                            "将跳过"
                                        } else if dir != item.dir {
                                            "类型不同"
                                        } else if replace {
                                            "将覆盖"
                                        } else {
                                            "已存在"
                                        },
                                    ))
                                })
                        })),
                );
        if !resume {
            let mut row = div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap_2()
                .text_sm()
                .child(div().text_color(rgb(p.text_muted)).child("遇到同名项"));
            for (i, (choice, label)) in [
                (Conflict::Stop, "停止该项"),
                (Conflict::Skip, "跳过"),
                (
                    Conflict::Replace,
                    if folders > 0 {
                        "合并并覆盖"
                    } else {
                        "覆盖文件"
                    },
                ),
                (Conflict::KeepBoth, "保留两份"),
            ]
            .into_iter()
            .enumerate()
            {
                row = row.child(
                    Button::new(("conflict", i))
                        .debug_selector(|| format!("conflict-{i}"))
                        .small()
                        .when(plan.options.conflict == choice, |b| b.primary())
                        .label(label)
                        .on_click(cx.listener(move |ui, _, _, cx| {
                            if let Some((_, plans, overwrite)) = &mut ui.proposed {
                                *overwrite = false;
                                choose_policy(plans, choice);
                                cx.notify();
                            }
                        })),
                );
            }
            panel = panel.child(row);
            if folders > 0 && !replace {
                panel = panel.child(
                    gpui_component::checkbox::Checkbox::new("merge-folders")
                        .debug_selector(|| "merge-folders".into())
                        .label("合并同名文件夹，内部文件按上面的方式处理")
                        .checked(plan.options.merge)
                        .on_click(cx.listener(|ui, checked, _, cx| {
                            if let Some((_, plans, _)) = &mut ui.proposed {
                                for item in plans {
                                    item.options.merge = *checked;
                                }
                                cx.notify();
                            }
                        })),
                );
            }
        }
        let hint = if resume {
            "核对临时文件后，从中断位置继续。"
        } else {
            match plan.options.conflict {
                Conflict::Replace if folders > 0 => {
                    "合并同名文件夹，覆盖其中的同名文件。只在目标中存在的文件会保留。"
                }
                Conflict::Replace => "同名文件将被覆盖，原内容无法撤销。",
                Conflict::Skip => "保留目标中已有的内容，只传输未冲突的项目。",
                Conflict::KeepBoth => "为冲突项目自动添加序号，保留原件和新副本。",
                Conflict::Stop => "同名项会停止传输。要更新已有内容，请选择覆盖。",
            }
        };
        panel
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(if replace { p.warn } else { p.text_muted }))
                    .child(hint),
            )
            .child(
                div()
                    .pt_3()
                    .border_t_1()
                    .border_color(rgb(p.border_subtle))
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("back")
                            .debug_selector(|| "back".into())
                            .label("取消")
                            .on_click(cx.listener(|ui, _, w, cx| {
                                ui.proposed = None;
                                ui.restore_focus(w, cx);
                                cx.notify()
                            })),
                    )
                    .child(
                        Button::new("send-file")
                            .debug_selector(|| "send-file".into())
                            .when(replace, |b| b.danger())
                            .when(!replace, |b| b.primary())
                            .label(if resume {
                                "断点续传".to_owned()
                            } else if replace && folders > 0 {
                                "确认合并并覆盖".to_owned()
                            } else if replace {
                                format!("覆盖并{verb}")
                            } else {
                                format!("开始{verb}")
                            })
                            .on_click(cx.listener(|ui, _, _, cx| ui.submit_transfer(cx))),
                    ),
            )
    }

    pub fn transfer_panel(&self, cx: &mut Context<Self>) -> Div {
        let panel = if let Some((id, plans, _)) = &self.proposed
            && !plans.is_empty()
        {
            self.transfer_confirmation(*id, plans, cx)
        } else {
            let active_count = self.jobs.iter().filter(|t| t.state.active()).count();
            let jobs = self.visible_jobs();
            let conflicts = jobs.iter().filter(|job| is_conflict(job)).count();
            let mut panel = theme::card_chrome(724.)
                .max_w_full()
                .max_h(relative(1.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .pb_2()
                        .border_b_1()
                        .border_color(rgb(theme::p().border_subtle))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_base()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("传输队列"),
                                )
                                .child(theme::pill(
                                    format!(
                                        "进行中 {active_count} · 待处理 {conflicts} · 共 {}",
                                        jobs.len()
                                    ),
                                    theme::p().text_muted,
                                    theme::p().accent_bg,
                                )),
                        )
                        .child(
                            Button::new("back")
                                .debug_selector(|| "back".into())
                                .small()
                                .label("返回工作区")
                                .on_click(cx.listener(|ui, _, w, cx| {
                                    ui.queue_visible = false;
                                    ui.error = None;
                                    ui.restore_focus(w, cx);
                                    cx.notify();
                                })),
                        ),
                )
                .when_some(self.error, |p, e| p.child(theme::alert(e)));
            // Only offer a batch for conflicts between the same two directories on the live host.
            if let Some(first) = jobs.iter().copied().find(|j| {
                is_conflict(j)
                    && self.live_id() == Some(j.session)
                    && self
                        .current()
                        .and_then(|t| t.connection.as_ref())
                        .is_some_and(|c| c.target == j.target)
            }) {
                let session = first.session;
                let ids: Vec<_> = jobs
                    .iter()
                    .filter(|t| is_conflict(t) && same_route(first, t))
                    .map(|t| t.id)
                    .collect();
                if ids.len() > 1 {
                    let incompatible = jobs
                        .iter()
                        .any(|job| ids.contains(&job.id) && type_mismatch(job));
                    panel = panel.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(rgba(theme::p().warn_bg))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .child(format!("同一目标目录有 {} 项重名", ids.len())),
                            )
                            .child(
                                Button::new("resolve-conflicts")
                                    .debug_selector(|| "resolve-conflicts".into())
                                    .small()
                                    .primary()
                                    .label("批量处理")
                                    .on_click(cx.listener(move |ui, _, _, cx| {
                                        if ui.live_id() != Some(session) {
                                            return;
                                        }
                                        let mut plans: Vec<_> = ui
                                            .visible_jobs()
                                            .into_iter()
                                            .filter(|j| ids.contains(&j.id) && is_conflict(j))
                                            .map(|j| j.plan.clone())
                                            .collect();
                                        if plans.len() != ids.len() {
                                            ui.error = Some("队列已变化，请重新选择。");
                                        } else {
                                            choose_policy(
                                                &mut plans,
                                                if incompatible {
                                                    Conflict::KeepBoth
                                                } else {
                                                    Conflict::Replace
                                                },
                                            );
                                            ui.error = None;
                                            ui.proposed = Some((session, plans, !incompatible));
                                        }
                                        cx.notify();
                                    })),
                            ),
                    );
                }
            }
            panel.child(self.transfer_jobs(jobs, cx))
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .text_color(rgb(theme::p().text))
            .child(panel)
    }

    fn transfer_jobs(&self, jobs: Vec<&Transfer>, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut list = div()
            .id("jobs")
            .debug_selector(|| {
                self.jobs
                    .first()
                    .map_or("empty".to_owned(), |j| format!("task-{:?}", j.state))
            })
            .min_h_0()
            .max_h(px(380.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2();
        if self.jobs.is_empty() {
            list = list.child(
                div()
                    .py_8()
                    .px_4()
                    .rounded_xl()
                    .bg(rgb(theme::p().surface))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(icons::icon("transfer", 22., theme::p().text_dim))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::p().text))
                            .child("暂无传输任务"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::p().text_muted))
                            .child("打开 SSH 会话的「终端目录」，选择文件或文件夹进行传输。"),
                    ),
            );
        }
        for job in jobs {
            let conflict = is_conflict(job);
            let id = job.id;
            let direction = if job.plan.options.peer.is_some() {
                "跨会话"
            } else if job.plan.from == Side::Local {
                "上传"
            } else {
                "下载"
            };
            let (status, s_fg, s_bg, bar_color) = match job.state {
                State::Paused => (
                    "已暂停",
                    theme::p().warn,
                    theme::p().warn_bg,
                    theme::p().warn,
                ),
                State::Skipped => (
                    "已跳过",
                    theme::p().text_muted,
                    theme::p().info_bg,
                    theme::p().info,
                ),
                State::Queued => (
                    "排队中",
                    theme::p().text_muted,
                    theme::p().info_bg,
                    theme::p().info,
                ),
                State::Running => (
                    "传输中",
                    theme::p().info,
                    theme::p().info_bg,
                    theme::p().accent,
                ),
                State::Canceling => (
                    "正在取消",
                    theme::p().warn,
                    theme::p().warn_bg,
                    theme::p().warn,
                ),
                State::Committing => (
                    "正在完成",
                    theme::p().accent_text,
                    theme::p().accent_bg,
                    theme::p().accent,
                ),
                State::Done => (
                    "已完成",
                    theme::p().success_text,
                    theme::p().success_bg,
                    theme::p().success,
                ),
                State::Failed(_) if conflict => (
                    if job.plan.dir {
                        "文件夹重名"
                    } else {
                        "目标已存在"
                    },
                    theme::p().warn,
                    theme::p().warn_bg,
                    theme::p().warn,
                ),
                State::Failed(e) => (
                    e.message(),
                    theme::p().danger,
                    theme::p().danger_bg,
                    theme::p().danger,
                ),
            };
            let ratio = if matches!(job.state, State::Done) {
                1.0_f32
            } else if job.total > 0 {
                (job.bytes as f64 / job.total as f64).clamp(0.0, 1.0) as f32
            } else {
                0.0_f32
            };
            let mut row = div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_3()
                .p_3()
                .rounded_lg()
                .bg(rgb(theme::p().canvas))
                .border_1()
                .border_color(rgb(theme::p().border_subtle))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(theme::pill(direction, theme::p().info, theme::p().info_bg))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(format!(
                                            "{}  ·  {}@{}:{}",
                                            job.plan.name,
                                            job.target.user,
                                            job.target.host,
                                            job.target.port
                                        )),
                                )
                                .child(theme::pill(status, s_fg, s_bg)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(theme::p().text_muted))
                                .child(if let Some(peer) = job.plan.options.peer {
                                    format!(
                                        "#{} {} → #{peer} {}",
                                        job.session, job.plan.remote, job.plan.local
                                    )
                                } else {
                                    format!(
                                        "{}  →  {}",
                                        if job.plan.from == Side::Local {
                                            &job.plan.local
                                        } else {
                                            &job.plan.remote
                                        },
                                        if job.plan.from == Side::Local {
                                            &job.plan.remote
                                        } else {
                                            &job.plan.local
                                        }
                                    )
                                })
                                .when(job.skipped > 0, |d| {
                                    d.child(format!(" · 跳过 {} 项", job.skipped))
                                }),
                        )
                        .when(!job.plan.dir && !conflict, |d| {
                            d.child(
                                div()
                                    .w_full()
                                    .h(px(5.))
                                    .rounded_full()
                                    .bg(rgb(theme::p().elevated))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(ratio))
                                            .rounded_full()
                                            .bg(rgb(bar_color)),
                                    ),
                            )
                        })
                        .when(!conflict, |d| {
                            d.child(
                                div()
                                    .font_family(crate::theme::MONO)
                                    .text_xs()
                                    .text_color(rgb(theme::p().text_muted))
                                    .child(if job.plan.dir {
                                        // Directory size is unknown until traversal finishes.
                                        format!(
                                            "文件夹 · 已传输 {} · {}/s",
                                            theme::format_bytes(job.bytes),
                                            theme::format_bytes(job.speed)
                                        )
                                    } else {
                                        format!(
                                            "{:.0}%  ·  {} / {}  ·  {}/s",
                                            ratio * 100.,
                                            theme::format_bytes(job.bytes),
                                            theme::format_bytes(job.total),
                                            theme::format_bytes(job.speed)
                                        )
                                    }),
                            )
                        }),
                );
            if matches!(job.state, State::Running | State::Paused) {
                let pause = job.state == State::Running;
                row = row.child(
                    Button::new(("pause-transfer", id as usize))
                        .xsmall()
                        .label(if pause { "暂停" } else { "继续" })
                        .on_click(cx.listener(move |ui, _, _, cx| {
                            if ui
                                .requests
                                .try_send(Request::PauseTransfer(id, pause))
                                .is_err()
                            {
                                ui.error = Some("未发送任务控制请求，请重试。");
                                cx.notify()
                            }
                        })),
                );
            }
            match job.state {
                State::Queued | State::Running | State::Paused => {
                    row = row.child(
                        Button::new(("cancel-transfer", id as usize))
                            .xsmall()
                            .label("取消")
                            .on_click(cx.listener(move |ui, _, _, cx| {
                                if ui.requests.try_send(Request::CancelTransfer(id)).is_err() {
                                    ui.error = Some("未发送取消请求，请重试。");
                                    cx.notify()
                                }
                            })),
                    );
                }
                State::Failed(_) => {
                    row = row.child(
                        Button::new(("retry", id as usize))
                            .debug_selector(|| format!("retry-transfer-{id}"))
                            .small()
                            .when(conflict, |b| b.primary())
                            .label(if job.resumable {
                                "断点续传"
                            } else if type_mismatch(job) {
                                "保留两份…"
                            } else if conflict && job.plan.dir {
                                "合并并覆盖…"
                            } else if conflict {
                                "覆盖…"
                            } else {
                                "重试"
                            })
                            .on_click(cx.listener(move |ui, _, _, cx| ui.retry(id, cx))),
                    );
                }
                _ => {}
            }
            list = list.child(row);
        }
        list
    }
}
