use super::*;
use protocol::files::{Problem, Side, State};

impl EasyCatty {
    pub fn submit_transfer(&mut self, cx: &mut Context<Self>) {
        let Some((id, plan, overwrite)) = self.proposed.take() else {
            return;
        };
        self.error = if self.live_id() != Some(id) {
            Some("目标会话已变化，未发送任务。")
        } else if self
            .requests
            .try_send(Request::Transfer(id, plan, overwrite))
            .is_err()
        {
            Some("队列不可用，未发送任务。")
        } else {
            None
        };
        self.queue_visible = true;
        cx.notify();
    }

    pub fn retry(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(job) = self.jobs.iter().find(|t| t.id == id) else {
            return;
        };
        let State::Failed(problem) = job.state else {
            return;
        };
        let target = self.current().and_then(|t| t.connection.as_ref());
        if let Some(session) = self.live_id()
            && target.is_some_and(|c| c.target == job.target)
        {
            self.error = None;
            self.proposed = Some((session, job.plan.clone(), problem == Problem::Exists));
        } else {
            self.error = Some("先切换到原主机、账号及相同指纹的在线会话，再重试。");
        }
        cx.notify();
    }

    pub fn transfer_panel(&self, cx: &mut Context<Self>) -> Div {
        let mut panel = theme::card_chrome(760.).max_h(px(540.));
        if let Some((id, plan, overwrite)) = &self.proposed {
            let target = self
                .current()
                .and_then(|t| t.connection.as_ref())
                .map(|c| format!("{} @ {} : {}", c.target.user, c.target.host, c.target.port))
                .unwrap_or_default();
            let (verb, src, dst) = match plan.from {
                Side::Local => ("上传", "本机", "远程"),
                Side::Remote => ("下载", "远程", "本机"),
            };
            let to = if plan.from == Side::Local {
                Side::Remote
            } else {
                Side::Local
            };
            panel = panel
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
                                .child(theme::pill(verb, theme::p().info, theme::p().info_bg))
                                .child(
                                    div()
                                        .text_base()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(format!("标签 {id}")),
                                ),
                        )
                        .child(
                            div()
                                .font_family(crate::theme::MONO)
                                .text_xs()
                                .text_color(rgb(theme::p().text_muted))
                                .child(target),
                        ),
                )
                .child(
                    div()
                        .id("copy-paths")
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_3()
                        .rounded_lg()
                        .bg(rgb(theme::p().canvas))
                        .border_1()
                        .border_color(rgb(theme::p().border_subtle))
                        .font_family(crate::theme::MONO)
                        .text_xs()
                        .text_color(rgb(theme::p().text))
                        .max_h(px(260.))
                        .overflow_scroll()
                        .child(format!("源（{src}）：{}", plan.path(plan.from)))
                        .child(format!("目标（{dst}）：{}", plan.path(to))),
                )
                .child(if *overwrite {
                    div()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .bg(rgba(theme::p().warn_bg))
                        .border_1()
                        .border_color(rgba(0xfbbf2448))
                        .text_xs()
                        .text_color(rgb(theme::p().warn))
                        .child("目标已存在。确认后将用完整的新文件替换原文件。")
                } else {
                    div()
                        .text_xs()
                        .text_color(rgb(theme::p().text_muted))
                        .child("目标已存在时会停止，不自动覆盖。")
                })
                .child(
                    div()
                        .pt_2()
                        .border_t_1()
                        .border_color(rgb(theme::p().border_subtle))
                        .flex()
                        .justify_end()
                        .gap_3()
                        .child(
                            Button::new("back")
                                .debug_selector(|| "back".into())
                                .small()
                                .label("取消")
                                .on_click(cx.listener(|ui, _, w, cx| {
                                    ui.proposed = None;
                                    ui.focus.focus(w);
                                    cx.notify()
                                })),
                        )
                        .child(
                            Button::new("send-file")
                                .debug_selector(|| "send-file".into())
                                .small()
                                .danger()
                                .label(if *overwrite {
                                    "确认覆盖"
                                } else {
                                    "确认传输"
                                })
                                .on_click(cx.listener(|ui, _, _, cx| ui.submit_transfer(cx))),
                        ),
                );
        } else {
            let active_count = self.jobs.iter().filter(|t| t.state.active()).count();
            panel = panel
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
                                    format!("进行中 {active_count} / 共 {}", self.jobs.len()),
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
                                    ui.focus.focus(w);
                                    cx.notify();
                                })),
                        ),
                )
                .when_some(self.error, |p, e| p.child(theme::alert(e)))
                .child(self.transfer_jobs(cx));
        }
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(theme::p().canvas))
            .text_color(rgb(theme::p().text))
            .child(panel)
    }

    pub fn transfer_queue_view(&self, cx: &mut Context<Self>) -> Div {
        let active_count = self.jobs.iter().filter(|t| t.state.active()).count();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(theme::pill(
                        format!("进行中 {active_count} / 共 {}", self.jobs.len()),
                        theme::p().text_muted,
                        theme::p().accent_bg,
                    ))
                    .child(
                        Button::new("back")
                            .debug_selector(|| "back".into())
                            .small()
                            .label("返回主机库")
                            .on_click(cx.listener(|ui, _, w, cx| {
                                ui.queue_visible = false;
                                ui.error = None;
                                ui.focus.focus(w);
                                cx.notify();
                            })),
                    ),
            )
            .child(self.transfer_jobs(cx))
    }

    fn transfer_jobs(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut list = div()
            .id("jobs")
            .debug_selector(|| {
                self.jobs
                    .first()
                    .map_or("empty".to_owned(), |j| format!("task-{:?}", j.state))
            })
            .max_h(px(370.))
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
                            .child("进入 SSH 会话并打开 SFTP 面板即可上传或下载文件。"),
                    ),
            );
        }
        for job in self.jobs.iter().rev() {
            let id = job.id;
            let direction = if job.plan.from == Side::Local {
                "上传"
            } else {
                "下载"
            };
            let (status, s_fg, s_bg, bar_color) = match job.state {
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
                                            "#{id} · {} · {}@{}:{}",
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
                        .child(
                            div()
                                .font_family(crate::theme::MONO)
                                .text_xs()
                                .text_color(rgb(theme::p().text_muted))
                                .child(format!(
                                    "{:.0}%  ·  {} / {}  ·  {}/s",
                                    ratio * 100.,
                                    theme::format_bytes(job.bytes),
                                    theme::format_bytes(job.total),
                                    theme::format_bytes(job.speed)
                                )),
                        ),
                );
            match job.state {
                State::Queued | State::Running => {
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
                State::Failed(problem) => {
                    row = row.child(
                        Button::new(("retry", id as usize))
                            .xsmall()
                            .label(if problem == Problem::Exists {
                                "核对覆盖"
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
