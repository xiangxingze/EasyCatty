use super::*;
use protocol::files::State;

impl EasyCatty {
    // Only fixed categories. Never include the current form, raw errors, paths or terminal.
    pub fn diagnostics(&self) -> String {
        let database = if self.book.library().is_ok() {
            "ready"
        } else {
            "unavailable"
        };
        let transfer = self.jobs.iter().rev().find_map(|job| match job.state {
            State::Failed(problem) => Some(problem),
            _ => None,
        });
        format!(
            "EasyCatty {} {}-{}\nlibrary={database}\nlast_login_error={:?}\ntransfer_error={transfer:?}\n",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            if cfg!(target_arch = "x86_64") {
                "x64"
            } else {
                std::env::consts::ARCH
            },
            self.last_failure
        )
    }

    fn retry_library(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.page = Page::Waiting("正在重新检查主机库…");
        cx.notify();
        let load = cx.background_spawn(async { Library::local() });
        cx.spawn_in(window, async move |this, cx| {
            let db = load.await;
            let _ = this.update_in(cx, |ui, w, cx| {
                if matches!(ui.page, Page::Waiting(_)) {
                    ui.book.load(db);
                    ui.apply(Update::Form(None), w, cx);
                }
            });
        })
        .detach();
    }

    pub fn maintenance(&self, cx: &mut Context<Self>) -> Div {
        let mut backup = theme::section_card()
            .bg(rgb(theme::p().surface))
            .child(theme::section_label("主机库备份与恢复"))
            .child(
                div()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .bg(rgb(theme::p().canvas))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .font_family(crate::theme::MONO)
                    .text_xs()
                    .text_color(rgb(theme::p().text_muted))
                    .child(if cfg!(windows) {
                        r"资料目录：%LOCALAPPDATA%\EasyCatty".to_owned()
                    } else {
                        Library::local_dir()
                            .map(|dir| format!("资料目录：{}", dir.display()))
                            .unwrap_or_else(|_| "资料目录不可用".to_owned())
                    }),
            );
        if let Err(reason) = self.book.library() {
            backup = backup
                .child(theme::alert(reason))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::p().text_muted))
                        .child("主机库未打开，已暂停新登录。先检查剩余空间、文件权限和程序版本，再重试。"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::p().text_dim))
                        .child("仍失败？退出程序，另存整个资料目录。在原位置复制迁移前的 before-migration-*.sqlite3 为 library.sqlite3，保留原文件和日志在另存目录。不要用空库覆盖原库。"),
                )
                .child(
                    Button::new("retry-library")
                        .debug_selector(|| "retry-library".into())
                        .small()
                        .primary()
                        .label("重新检查主机库")
                        .on_click(cx.listener(Self::retry_library)),
                );
        } else {
            backup = backup
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::p().text_muted))
                        .child("hosts.json 含地址、用户名、指纹和标签，请妥善保管。不会导出凭据、身份或私钥路径。已有文件不会被替换。"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::p().text_dim))
                        .child("恢复时将可信的 hosts.json 放入资料目录（仅限空主机库），登录前请重新核实指纹并重绑身份。"),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("export")
                                .debug_selector(|| "export".into())
                                .small()
                                .label("导出主机到 hosts.json")
                                .on_click(cx.listener(|ui, _, _, cx| {
                                    ui.error = Some(
                                        Library::local_dir()
                                            .and_then(|dir| {
                                                ui.book.library()?.export(&dir.join("hosts.json"))
                                            })
                                            .err()
                                            .unwrap_or("主机已导出，请将 hosts.json 移到安全位置。"),
                                    );
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("restore")
                                .debug_selector(|| "restore".into())
                                .small()
                                .label("确认来源可信，恢复配置")
                                .on_click(cx.listener(|ui, _, w, cx| {
                                    let result = Library::local_dir()
                                        .and_then(|dir| {
                                            ui.book.library()?.import(&dir.join("hosts.json"))
                                        })
                                        .and_then(|_| ui.book.refresh());
                                    if result.is_ok() {
                                        ui.select_host(0, w, cx);
                                        ui.book.filter = Filter::All;
                                        ui.book.group_filter = None;
                                        ui.book.search.update(cx, |s, cx| s.set_value("", w, cx));
                                        ui.page = Page::Form;
                                    }
                                    ui.error = Some(result.err().unwrap_or(
                                        "已恢复。请核实指纹并重新绑定缺失的身份，未发起连接。",
                                    ));
                                    cx.notify();
                                })),
                        ),
                );
        }
        let diagnostics = theme::section_card()
            .bg(rgb(theme::p().surface))
            .child(theme::section_label("脱敏诊断信息"))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::p().text_muted))
                    .child("仅包含状态类别与版本号，不包含主机地址、账号、凭据或终端内容。"),
            )
            .child(
                div()
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(theme::p().canvas))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .font_family(crate::theme::MONO)
                    .text_xs()
                    .text_color(rgb(theme::p().text_muted))
                    .child(self.diagnostics()),
            )
            .child(
                div().flex().justify_end().child(
                    Button::new("report")
                        .debug_selector(|| "report".into())
                        .small()
                        .ghost()
                        .label("保存为 diagnostics.txt")
                        .on_click(cx.listener(|ui, _, _, cx| {
                            ui.error = Some(
                                Library::local_dir()
                                    .and_then(|dir| {
                                        library::write_new(
                                            &dir.join("diagnostics.txt"),
                                            ui.diagnostics().as_bytes(),
                                        )
                                    })
                                    .err()
                                    .unwrap_or("脱敏报告已保存到资料目录，未上传。"),
                            );
                            cx.notify();
                        })),
                ),
            );
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(backup)
            .child(diagnostics)
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        Button::new("return")
                            .debug_selector(|| "maintenance-back".into())
                            .small()
                            .label("返回主机库")
                            .on_click(cx.listener(|ui, _, _, cx| {
                                ui.page = Page::Form;
                                ui.error = None;
                                cx.notify();
                            })),
                    ),
            )
    }
}
