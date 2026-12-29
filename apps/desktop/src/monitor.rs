use super::*;
use protocol::metrics::Sample;
use std::time::Duration;

pub const WIDTH: f32 = 336.;
const MAX_HISTORY: usize = 24;

#[derive(Default)]
pub struct MonitorState {
    pub session: Option<SessionId>,
    pub sample: Option<Sample>,
    pub error: Option<String>,
    pub cpu_history: Vec<f32>,
    pub mem_history: Vec<f32>,
    pub loading: bool,
    pub generation: u64,
}

impl MonitorState {
    pub fn reset(&mut self, session: Option<SessionId>) {
        self.session = session;
        self.sample = None;
        self.error = None;
        self.cpu_history.clear();
        self.mem_history.clear();
        self.loading = false;
    }
}

fn format_uptime(secs: u64) -> String {
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let mins = (secs % 3600) / 60;
    if days > 0 {
        format!("{days}天 {hours}时 {mins}分")
    } else if hours > 0 {
        format!("{hours}时 {mins}分")
    } else {
        format!("{mins}分")
    }
}

fn pct_color(pct: f32) -> u32 {
    if pct >= 90.0 {
        theme::p().danger
    } else if pct >= 75.0 {
        theme::p().warn
    } else {
        theme::p().accent
    }
}

fn sparkline(values: &[f32], bar_color: u32) -> Div {
    let mut row = div()
        .h(px(36.))
        .w_full()
        .flex()
        .items_end()
        .gap(px(2.))
        .px_1()
        .pt_1()
        .rounded_md()
        .bg(rgb(theme::p().input_bg))
        .border_1()
        .border_color(rgb(theme::p().border_subtle));
    let pad = MAX_HISTORY.saturating_sub(values.len());
    for _ in 0..pad {
        row = row.child(
            div()
                .flex_1()
                .h(px(2.))
                .rounded_t_sm()
                .bg(rgb(theme::p().elevated)),
        );
    }
    for &v in values {
        let h = ((v.clamp(0.0, 100.0) / 100.0) * 28.0).max(2.0);
        row = row.child(div().flex_1().h(px(h)).rounded_t_sm().bg(rgb(bar_color)));
    }
    row
}

fn progress_bar(pct: f32, color: u32) -> Div {
    let pct = pct.clamp(0.0, 100.0);
    div()
        .w_full()
        .h(px(6.))
        .rounded_full()
        .bg(rgb(theme::p().input_bg))
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(relative(pct / 100.0))
                .rounded_full()
                .bg(rgb(color)),
        )
}

impl EasyCatty {
    pub fn toggle_monitor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.monitor_visible = !self.monitor_visible;
        if self.monitor_visible {
            self.snippets_visible = false;
            self.ai_visible = false;
            self.start_monitor_loop(window, cx);
        } else {
            self.monitor.generation += 1;
            self.monitor.loading = false;
        }
        self.last_size = None;
        self.split_sizes.clear();
        self.focus.focus(window);
        cx.notify();
    }

    pub fn poll_monitor_now(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.live_id() else { return };
        if self.monitor.session != Some(id) {
            self.monitor.reset(Some(id));
        }
        if self.requests.try_send(Request::PollMetrics(id)).is_ok() {
            self.monitor.loading = true;
        }
        cx.notify();
    }

    pub fn start_monitor_loop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.live_id() else { return };
        if self.monitor.session != Some(id) {
            self.monitor.reset(Some(id));
        }
        self.monitor.generation += 1;
        let generation = self.monitor.generation;
        self.poll_monitor_now(cx);
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let keep = this
                    .update(cx, |ui, cx| {
                        if !ui.monitor_visible
                            || ui.monitor.generation != generation
                            || !matches!(ui.page, Page::Terminal(_))
                        {
                            return false;
                        }
                        let Some(cur) = ui.live_id() else {
                            return false;
                        };
                        if ui.monitor.session != Some(cur) {
                            ui.monitor.reset(Some(cur));
                        }
                        let _ = ui.requests.try_send(Request::PollMetrics(cur));
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn metrics_result(
        &mut self,
        id: SessionId,
        result: Result<Sample, String>,
        cx: &mut Context<Self>,
    ) {
        if self.active != Some(id) {
            return;
        }
        if self.monitor.session != Some(id) {
            self.monitor.reset(Some(id));
        }
        self.monitor.loading = false;
        match result {
            Ok(sample) => {
                let cpu = sample.cpu_pct;
                let mem = sample.mem_pct();
                self.monitor.cpu_history.push(cpu);
                if self.monitor.cpu_history.len() > MAX_HISTORY {
                    self.monitor.cpu_history.remove(0);
                }
                self.monitor.mem_history.push(mem);
                if self.monitor.mem_history.len() > MAX_HISTORY {
                    self.monitor.mem_history.remove(0);
                }
                self.monitor.sample = Some(sample);
                self.monitor.error = None;
            }
            Err(msg) => {
                self.monitor.error = Some(msg);
            }
        }
        cx.notify();
    }

    pub fn monitor_drawer(&self, cx: &mut Context<Self>) -> Div {
        let mut body = div()
            .id("monitor-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3();

        if let Some(err) = &self.monitor.error {
            body = body.child(
                div()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .bg(rgba(theme::p().danger_bg))
                    .border_1()
                    .border_color(rgba(theme::p().danger_border))
                    .text_xs()
                    .text_color(rgb(theme::p().danger))
                    .child(err.clone()),
            );
        }

        if let Some(s) = &self.monitor.sample {
            let cpu_col = pct_color(s.cpu_pct);
            let mem_pct = s.mem_pct();
            let mem_col = pct_color(mem_pct);
            let is_local = self.current().is_some_and(|t| t.local);

            // Host overview card
            body = body.child(
                div()
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(theme::p().surface))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::p().text))
                                    .truncate()
                                    .child(s.hostname.clone()),
                            )
                            .child(theme::chip(
                                format!("运行 {}", format_uptime(s.uptime_secs)),
                                theme::p().text_muted,
                            )),
                    )
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_xs()
                            .text_color(rgb(theme::p().text_dim))
                            .truncate()
                            .child(s.kernel.clone()),
                    ),
            );

            // CPU card
            body = body.child(
                div()
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(theme::p().surface))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(theme::p().text_muted))
                                    .child(format!("CPU · {} 核", s.cores)),
                            )
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(cpu_col))
                                    .child(format!("{:.1}%", s.cpu_pct)),
                            ),
                    )
                    .child(progress_bar(s.cpu_pct, cpu_col))
                    .child(sparkline(&self.monitor.cpu_history, cpu_col))
                    .when(!is_local, |card| {
                        card.child(
                            div()
                                .font_family("Consolas")
                                .text_xs()
                                .text_color(rgb(theme::p().text_dim))
                                .child(format!(
                                    "负载 {:.2} / {:.2} / {:.2}",
                                    s.load[0], s.load[1], s.load[2]
                                )),
                        )
                    }),
            );

            // Memory card
            body = body.child(
                div()
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(theme::p().surface))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(theme::p().text_muted))
                                    .child("内存"),
                            )
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(mem_col))
                                    .child(format!("{mem_pct:.1}%")),
                            ),
                    )
                    .child(progress_bar(mem_pct, mem_col))
                    .child(sparkline(&self.monitor.mem_history, mem_col))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .font_family("Consolas")
                            .text_xs()
                            .text_color(rgb(theme::p().text_dim))
                            .child(format!(
                                "{} / {}",
                                theme::format_bytes(s.mem_used),
                                theme::format_bytes(s.mem_total)
                            ))
                            .when(s.swap_total > 0, |row| {
                                row.child(format!("Swap {:.0}%", s.swap_pct()))
                            }),
                    ),
            );

            // Network I/O card (for Linux SSH hosts)
            if !s.net.is_empty() {
                let mut net_card = div()
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(theme::p().surface))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(theme::p().text_muted))
                                    .child("网络流量"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(theme::pill(
                                        format!("↓ {}/s", theme::format_bytes(s.rx_bps)),
                                        theme::p().success_text,
                                        theme::p().success_bg,
                                    ))
                                    .child(theme::pill(
                                        format!("↑ {}/s", theme::format_bytes(s.tx_bps)),
                                        theme::p().info,
                                        theme::p().info_bg,
                                    )),
                            ),
                    );
                for iface in s.net.iter().take(4) {
                    net_card = net_card.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .font_family("Consolas")
                            .text_xs()
                            .text_color(rgb(theme::p().text_dim))
                            .child(iface.iface.clone())
                            .child(format!(
                                "↓{} · ↑{}",
                                theme::format_bytes(iface.rx_bytes),
                                theme::format_bytes(iface.tx_bytes)
                            )),
                    );
                }
                body = body.child(net_card);
            }

            // Disks card
            if !s.disks.is_empty() {
                let mut disk_card = div()
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(theme::p().surface))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::p().text_muted))
                            .child("磁盘空间"),
                    );
                for disk in &s.disks {
                    let dp = disk.used_pct();
                    let dc = pct_color(dp);
                    disk_card = disk_card.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .font_family("Consolas")
                                    .text_xs()
                                    .child(
                                        div()
                                            .text_color(rgb(theme::p().text))
                                            .truncate()
                                            .child(disk.mount.clone()),
                                    )
                                    .child(div().text_color(rgb(theme::p().text_dim)).child(
                                        format!(
                                            "{} / {} ({dp:.0}%)",
                                            theme::format_bytes(disk.used_bytes),
                                            theme::format_bytes(disk.total_bytes)
                                        ),
                                    )),
                            )
                            .child(progress_bar(dp, dc)),
                    );
                }
                body = body.child(disk_card);
            }
        } else if self.monitor.error.is_none() {
            body = body.child(
                div()
                    .p_4()
                    .rounded_lg()
                    .bg(rgb(theme::p().surface))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .text_xs()
                    .text_color(rgb(theme::p().text_dim))
                    .child("正在通过独立只读通道采集主机指标…"),
            );
        }

        div()
            .w(px(WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(rgb(theme::p().chrome))
            .border_l_1()
            .border_color(rgb(theme::p().border_subtle))
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::p().text))
                                    .child("主机监控"),
                            )
                            .child(theme::pill(
                                "无侵入",
                                theme::p().success_text,
                                theme::p().success_bg,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("monitor-refresh")
                                    .xsmall()
                                    .ghost()
                                    .label(if self.monitor.loading {
                                        "…"
                                    } else {
                                        "刷新"
                                    })
                                    .on_click(cx.listener(|ui, _, _, cx| {
                                        ui.poll_monitor_now(cx);
                                    })),
                            )
                            .child(
                                Button::new("monitor-close")
                                    .xsmall()
                                    .ghost()
                                    .label("收起")
                                    .on_click(cx.listener(|ui, _, w, cx| {
                                        ui.toggle_monitor(w, cx);
                                    })),
                            ),
                    ),
            )
            .child(body)
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .text_xs()
                    .text_color(rgb(theme::p().text_dim))
                    .child("每 3 秒只读采集，关闭面板即停，不写主机、不污染历史"),
            )
    }
}
