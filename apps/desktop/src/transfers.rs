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
        let mut panel = div()
            .flex()
            .flex_col()
            .w(px(760.))
            .max_h(px(500.))
            .p_5()
            .gap_3()
            .rounded_xl()
            .bg(rgb(0x14202e));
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
                .child(format!("{verb} · 标签 {id} · {target}"))
                .child(
                    div()
                        .id("copy-paths")
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_3()
                        .bg(rgb(0x0b121d))
                        .max_h(px(260.))
                        .overflow_scroll()
                        .child(format!("源（{src}）：{}", plan.path(plan.from)))
                        .child(format!("目标（{dst}）：{}", plan.path(to))),
                )
                .child(if *overwrite {
                    "目标已存在。确认后将用完整的新文件替换原文件。"
                } else {
                    "目标已存在时会停止，不自动覆盖。"
                })
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            Button::new("back")
                                .debug_selector(|| "back".into())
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
            panel = panel
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child("传输队列")
                        .child(
                            Button::new("back")
                                .debug_selector(|| "back".into())
                                .label("返回工作区")
                                .on_click(cx.listener(|ui, _, w, cx| {
                                    ui.queue_visible = false;
                                    ui.error = None;
                                    ui.focus.focus(w);
                                    cx.notify();
                                })),
                        ),
                )
                .when_some(self.error, |p, e| {
                    p.child(div().text_color(rgb(0xffa398)).child(e))
                });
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
            for job in self.jobs.iter().rev() {
                let id = job.id;
                let direction = if job.plan.from == Side::Local {
                    "上传"
                } else {
                    "下载"
                };
                let status = match job.state {
                    State::Queued => "排队中",
                    State::Running => "传输中",
                    State::Canceling => "正在取消",
                    State::Committing => "正在完成",
                    State::Done => "已完成",
                    State::Failed(e) => e.message(),
                };
                let mut row = div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .rounded_md()
                    .bg(rgb(0x0b121d))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().truncate().child(format!(
                                "#{id} · {direction} · {} @ {} : {} · {}",
                                job.target.user, job.target.host, job.target.port, job.plan.name
                            )))
                            .child(div().text_sm().text_color(rgb(0x9de6d0)).child(format!(
                                "{status}  ·  {} / {} B  ·  {:.1} KiB/s",
                                job.bytes,
                                job.total,
                                job.speed as f64 / 1024.
                            ))),
                    );
                match job.state {
                    State::Queued | State::Running => {
                        row = row.child(
                            Button::new(("cancel-transfer", id as usize))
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
            panel = panel.child(list);
        }
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x0b121d))
            .text_color(rgb(0xe7eff8))
            .child(panel)
    }
}
