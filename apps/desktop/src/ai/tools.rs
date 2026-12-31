//! Built-in tools use the existing session-host requests, never a second SSH connection.
use super::*;
use protocol::files::{Browse, Folder, Problem, Side, TextFile};
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Access {
    None,
    Local,
    Remote,
}

impl Access {
    pub(super) fn tools(self, format: ApiFormat) -> Vec<Value> {
        let mut tools = Vec::new();
        let mut add = |name: &str, description: &str, mut props: Value, required: &[&str]| {
            props["reason"] = json!({"type":"string","description":"简述操作目的"});
            let mut tool = json!({"name":name,"description":description,
                "parameters":{"type":"object","properties":props,"required":required}});
            if format == ApiFormat::Responses {
                tool["type"] = "function".into();
                tool["strict"] = false.into();
            } else {
                tool = json!({"type":"function","function":tool});
            }
            tools.push(tool);
        };
        let string = json!({"type":"string"});
        let start =
            json!({"type":"integer","minimum":1,"description":"从第几行或第几项开始，默认 1"});
        if self != Self::None {
            add(
                "run_command",
                "在绑定的会话执行单行命令，返回 stdout、stderr 和退出码。",
                json!({"command":string}),
                &["command"],
            );
            add(
                "host_metrics",
                "读取当前主机最近的 CPU、内存、负载、磁盘和网速采样，不运行命令。",
                json!({}),
                &[],
            );
        }
        if self == Self::Remote {
            add(
                "list_directory",
                "列出终端目录，path 省略时使用当前目录，query 按名称过滤。每页至多 80 项。",
                json!({"path":string,"query":string,"start":start}),
                &[],
            );
            add(
                "read_file",
                "按绝对路径读取终端 UTF-8 文本文件，返回带行号的内容。",
                json!({"path":string,"start":start}),
                &["path"],
            );
            add(
                "search_file",
                "按绝对路径在单个终端文本文件中查找字面量 query，返回匹配的行号与内容。",
                json!({"path":string,"query":string,"start":start}),
                &["path", "query"],
            );
            add(
                "edit_file",
                "对已存在的终端文本文件提议一次精确替换。old_text 必须唯一且非空。提交前用户核对差异。",
                json!({"path":string, "old_text":string, "new_text":string}),
                &["path", "old_text", "new_text"],
            );
        }
        tools
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Command(String),
    // Only constructed from a user action on a verified write.
    Restore(String),
    Metrics,
    List {
        path: String,
        query: String,
        start: usize,
    },
    Read {
        path: String,
        query: Option<String>,
        start: usize,
    },
    Edit {
        path: String,
        old: String,
        new: String,
    },
}

impl Action {
    // Exact matches only. The risk badge is not an authorization rule.
    pub(super) fn can_auto_run(&self) -> bool {
        match self {
            Self::Metrics => true,
            Self::Command(s) => matches!(
                s.as_str(),
                "pwd" | "whoami" | "uptime" | "uname -a" | "df -h" | "free -h"
            ),
            _ => false,
        }
    }

    pub(super) fn parse(name: &str, args: &Value) -> Option<Self> {
        if !args.is_object() {
            return None;
        }
        let text = |key: &str| {
            args[key]
                .as_str()
                .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        };
        let path = || {
            text("path")
                .filter(|p| {
                    p.starts_with('/')
                        && p.len() <= 4096
                        && !p.split('/').any(|v| matches!(v, "." | ".."))
                })
                .map(str::to_owned)
        };
        let start = match args.get("start") {
            None => 1,
            Some(n) => n.as_u64().filter(|n| (1..=524288).contains(n))? as usize,
        };
        Some(match name {
            "run_command" => {
                let cmd = text("command")?.trim();
                if cmd.is_empty() {
                    return None;
                }
                Self::Command(cmd.into())
            }
            "host_metrics" => Self::Metrics,
            "list_directory" => Self::List {
                path: match args.get("path") {
                    None => ".".into(),
                    Some(v) if v == "." || v == "" => ".".into(),
                    _ => path()?,
                },
                query: if args.get("query").is_none() || args["query"] == "" {
                    String::new()
                } else {
                    text("query")?.to_owned()
                },
                start,
            },
            "read_file" | "search_file" => Self::Read {
                path: path()?,
                start,
                query: if name == "search_file" {
                    Some(text("query")?.into())
                } else {
                    None
                },
            },
            "edit_file" => {
                let old = args["old_text"].as_str()?;
                let new = args["new_text"].as_str()?;
                if old.is_empty()
                    || old == new
                    || old.len() + new.len() > 16 * 1024
                    || [old, new].iter().any(|s| {
                        s.contains("[REDACTED")
                            || s.chars()
                                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
                    })
                {
                    return None;
                }
                Self::Edit {
                    path: path()?,
                    old: old.into(),
                    new: new.into(),
                }
            }
            _ => return None,
        })
    }

    pub(super) fn remote_only(&self) -> bool {
        !matches!(self, Self::Command(_) | Self::Metrics)
    }

    pub(super) fn label(&self) -> Option<&'static str> {
        Some(match self {
            Self::Command(_) => return None,
            Self::Restore(_) => "回滚文件",
            Self::Metrics => "主机监控",
            Self::List { .. } => "列出目录",
            Self::Read { query: None, .. } => "读取文件",
            Self::Read { .. } => "搜索文件",
            Self::Edit { .. } => "读取并生成差异",
        })
    }

    pub(super) fn description(&self) -> String {
        match self {
            Self::Command(cmd) => cmd.clone(),
            Self::Metrics => "CPU、内存、磁盘、负载和网速".into(),
            Self::List { path, query, start } => {
                let mut s = if path == "." {
                    "登录目录".into()
                } else {
                    path.clone()
                };
                if !query.is_empty() {
                    s.push_str(&format!("\n名称包含：{query}"))
                }
                if *start > 1 {
                    s.push_str(&format!("\n从第 {start} 项开始"))
                }
                s
            }
            Self::Read { path, query, start } => {
                let mut s = path.clone();
                if let Some(q) = query {
                    s.push_str(&format!("\n查找：{q}"))
                }
                if *start > 1 {
                    s.push_str(&format!("\n从第 {start} 行开始"))
                }
                s
            }
            Self::Edit { path, .. } | Self::Restore(path) => path.clone(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum FilePhase {
    Start,
    Writing,
    Verify(Option<u32>),
}

// One verified before/after pair per conversation, never serialized or sent to the model.
pub(super) struct Undo {
    pub card_id: u64,
    before: String,
    after: TextFile,
}

#[derive(Clone, Debug)]
pub(super) struct Change {
    pub line: usize,
    pub before: String,
    pub after: String,
}

fn preview(file: &TextFile, old: &str, new: &str) -> Result<Change, String> {
    let source = &file.content;
    let pos = source.find(old).ok_or("未找到原文，请重新读取文件。")?;
    let end = pos + old.len();
    if source.rfind(old) != Some(pos) {
        return Err("原文不唯一，请提供更多上下文。".into());
    }
    if file.mtime.is_none()
        || source.len() - old.len() + new.len() > editor::MAX_EDIT_BYTES as usize
    {
        return Err("无法确认文件版本或修改后超过 512 KiB，未写入。".into());
    }
    let left = source[..pos].rsplit('\n').next().unwrap_or_default();
    let right = source[end..].split('\n').next().unwrap_or_default();
    if left.len() + right.len() > 4096 {
        return Err("单行过长，请在编辑器中核对修改。".into());
    }
    Ok(Change {
        line: source[..pos].matches('\n').count() + 1,
        before: format!("{left}{old}{right}"),
        after: format!("{left}{new}{right}"),
    })
}

fn directory_page(folder: Folder, query: &str, start: usize) -> String {
    let mut out = format!("{}\n", folder.path);
    let mut count = 0;
    for entry in folder
        .entries
        .into_iter()
        .filter(|e| e.name.contains(query))
        .skip(start - 1)
    {
        let row = if entry.dir {
            format!("{}/\n", entry.name)
        } else {
            format!("{}\t{} B\n", entry.name, entry.size)
        };
        if count == 80 || out.len() + row.len() > TOOL_OUTPUT_MODEL_LIMIT - 80 {
            out.push_str(&format!("还有更多，下一页 start={}", start + count));
            break;
        }
        out.push_str(&row);
        count += 1;
    }
    if count == 0 {
        out.push_str("没有匹配的条目。");
    }
    out
}

fn file_page(file: TextFile, query: Option<&str>, start: usize) -> String {
    // Redact before matching or paging so a page cannot start inside a private key.
    let clean = redact_sensitive(&file.content);
    let mut out = String::new();
    for (i, line) in clean.lines().enumerate().skip(start - 1) {
        if query.is_some_and(|q| !line.contains(q)) {
            continue;
        }
        let row = format!("{}: {}\n", i + 1, truncate_bytes(line, 2048));
        if out.len() + row.len() > TOOL_OUTPUT_MODEL_LIMIT - 80 {
            out.push_str(&format!("还有更多，下一页 start={}", i + 1));
            break;
        }
        out.push_str(&row);
    }
    if out.is_empty() {
        out.push_str("没有匹配的行或已到文件末尾。");
    }
    out
}

impl EasyCatty {
    fn agent_metrics(&self, id: SessionId) -> Result<String, String> {
        let m = &self.monitor;
        let sample = m
            .sample
            .as_ref()
            .filter(|_| m.session == Some(id) && m.error.is_none())
            .ok_or("当前主机暂无监控采样，请稍后再试。")?;
        Ok(json!({
            "cpu_pct":sample.cpu_pct, "cores":sample.cores, "load":sample.load,
            "uptime_secs":sample.uptime_secs, "mem_used_bytes":sample.mem_used, "mem_total_bytes":sample.mem_total,
            "swap_used_bytes":sample.swap_used,"swap_total_bytes":sample.swap_total,
            "disks":sample.disks, "rx_bytes_per_sec":m.net_ready.then_some(sample.rx_bps),
            "tx_bytes_per_sec":m.net_ready.then_some(sample.tx_bps)
        }).to_string())
    }

    pub(super) fn dispatch_tool_exec(&mut self, item: QueuedTool, cx: &mut Context<Self>) {
        let Some(sid) = self.agent_session() else {
            if let Some(card) = self.ai.card_mut(item.card_id) {
                card.status = ToolStatus::Rejected;
            }
            self.stop_ai_run(cx);
            self.ai.error = Some("会话已变更，操作未执行。".into());
            return;
        };
        self.browse_ticket += 1;
        let ticket = self.browse_ticket;
        if let Some(card) = self.ai.card_mut(item.card_id) {
            card.status = ToolStatus::Running;
            card.error = None;
        }
        self.ai.busy = true;
        let active = RunningExec {
            ticket,
            session_id: sid,
            run_id: self.ai.run_id,
            item,
            phase: FilePhase::Start,
        };
        if active.item.action.remote_only()
            && self
                .current()
                .is_none_or(|t| t.local || t.connection.is_none())
        {
            self.finish_native(active, Err("文件工具仅适用于当前 SSH 会话。".into()), cx);
            return;
        }
        let request = match &active.item.action {
            Action::Command(cmd) => Request::ExecCommand(sid, ticket, cmd.clone()),
            Action::Metrics => {
                let result = self.agent_metrics(sid);
                self.finish_native(active, result, cx);
                return;
            }
            Action::List { path, .. } => Request::Browse(
                sid,
                Browse {
                    ticket,
                    side: Side::Remote,
                    path: path.clone(),
                    action: None,
                },
            ),
            Action::Read { path, .. } | Action::Edit { path, .. } | Action::Restore(path) => {
                Request::ReadFile(sid, ticket, path.clone())
            }
        };
        self.start_request(active, request, cx);
    }

    fn start_request(&mut self, active: RunningExec, request: Request, cx: &mut Context<Self>) {
        if self.requests.try_send(request).is_err() {
            if let Some(card) = self.ai.card_mut(active.item.card_id) {
                card.status = ToolStatus::Failed;
                card.error = Some(
                    if matches!(active.phase, FilePhase::Verify(_)) {
                        "写入已返回，但无法发出回读请求，请手动核对。"
                    } else {
                        "请求未发出，请稍后重试。"
                    }
                    .into(),
                );
                card.expanded = true;
            }
            self.stop_ai_run(cx);
        } else {
            self.ai.running = Some(active);
        }
        cx.notify();
    }

    // The editor, directory browser and agent allocate from the same monotonically increasing ticket.
    pub(crate) fn agent_file_pending(&self, id: SessionId, ticket: u64) -> bool {
        self.ai.running.as_ref().is_some_and(|r| {
            r.session_id == id && r.ticket == ticket && r.item.action.remote_only()
        })
    }

    fn finish_native(
        &mut self,
        active: RunningExec,
        result: Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        if self.agent_session() != Some(active.session_id) || self.ai.run_id != active.run_id {
            self.stop_ai_run(cx);
            return;
        }
        let (mut output, failed) = match result {
            Ok(s) => (s, false),
            Err(e) => (format!("操作失败：{e}"), true),
        };
        output = redact_sensitive(&output);
        let limited = truncate_bytes(&output, TOOL_OUTPUT_MODEL_LIMIT);
        if let Some(card) = self.ai.card_mut(active.item.card_id) {
            card.status = if failed {
                ToolStatus::Failed
            } else {
                ToolStatus::Done
            };
            card.truncated = limited.len() != output.len();
            card.expanded = failed;
            card.stdout = limited.clone();
        }
        let Some(call_id) = active.item.tool_call_id else {
            self.ai.busy = false;
            cx.notify();
            return;
        };
        self.ai
            .llm_history
            .push(self.ai.config.format.tool_result(call_id, &limited));
        self.pump_ai_tool_queue(cx);
    }

    pub(crate) fn agent_folder_result(
        &mut self,
        result: Result<Folder, Problem>,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.ai.running.take() else {
            return;
        };
        let Action::List { query, start, .. } = &active.item.action else {
            self.stop_ai_run(cx);
            return;
        };
        let output = result
            .map(|f| directory_page(f, query, *start))
            .map_err(|e| e.message().to_owned());
        self.finish_native(active, output, cx);
    }

    pub(crate) fn agent_file_result(
        &mut self,
        result: Result<TextFile, Problem>,
        cx: &mut Context<Self>,
    ) {
        let Some(mut active) = self.ai.running.take() else {
            return;
        };
        if self.agent_session() != Some(active.session_id)
            || self.ai.run_id != active.run_id
            || matches!(active.phase, FilePhase::Writing)
        {
            self.stop_ai_run(cx);
            return;
        }
        if let FilePhase::Verify(mtime) = active.phase {
            let verified = self.verify_change(&mut active, result, mtime);
            self.finish_native(active, verified, cx);
            return;
        }
        let file = match result {
            Ok(f) => f,
            Err(e) => {
                self.finish_native(active, Err(e.message().into()), cx);
                return;
            }
        };
        match &active.item.action {
            Action::Read { path, query, start } => {
                if *path != file.path {
                    self.finish_native(active, Err("路径已改变，请核对实际文件路径。".into()), cx);
                    return;
                }
                let text = file_page(file, query.as_deref(), *start);
                self.finish_native(active, Ok(text), cx);
            }
            Action::Edit { path, .. } | Action::Restore(path) => {
                if file.path != *path
                    || self
                        .editor
                        .as_ref()
                        .is_some_and(|e| e.session == active.session_id && e.path == *path)
                {
                    self.finish_native(
                        active,
                        Err("路径已变化或文件正在编辑，请先在终端目录核对。".into()),
                        cx,
                    );
                    return;
                }
                let updated = match &active.item.action {
                    Action::Restore(_) => self
                        .ai
                        .undo
                        .as_ref()
                        .filter(|u| u.after == file)
                        .map(|u| u.before.clone()),
                    Action::Edit { old, new, .. } if active.item.original.is_some() => active
                        .item
                        .original
                        .as_ref()
                        .filter(|original| **original == file)
                        .map(|_| file.content.replacen(old, new, 1)),
                    Action::Edit { old, new, .. } => {
                        let change = match preview(&file, old, new) {
                            Ok(d) => d,
                            Err(e) => {
                                self.finish_native(active, Err(e), cx);
                                return;
                            }
                        };
                        // Rotate the approval ID so a delayed second click cannot approve the write.
                        self.ai.next_card_id += 1;
                        let id = self.ai.next_card_id;
                        if let Some(card) = self.ai.card_mut(active.item.card_id) {
                            card.id = id;
                            card.status = ToolStatus::PendingApproval;
                            card.native = Some("修改文件");
                            card.risk = RiskLevel::Modify;
                            card.risk_note = "仅写入下方差异。文件已变化时将中止。";
                            card.diff = Some(change);
                        }
                        active.item.card_id = id;
                        active.item.original = Some(file);
                        self.ai.queue.insert(0, active.item);
                        self.pump_ai_tool_queue(cx);
                        return;
                    }
                    _ => unreachable!(),
                };
                let Some(updated) = updated else {
                    self.finish_native(active, Err(Problem::Changed.message().into()), cx);
                    return;
                };
                self.browse_ticket += 1;
                active.ticket = self.browse_ticket;
                active.phase = FilePhase::Writing;
                let req = Request::WriteFile(
                    active.session_id,
                    active.ticket,
                    file.path,
                    updated,
                    file.mtime,
                );
                self.start_request(active, req, cx);
            }
            _ => self.stop_ai_run(cx),
        }
    }

    pub(crate) fn agent_saved_result(
        &mut self,
        result: Result<Option<u32>, Problem>,
        cx: &mut Context<Self>,
    ) {
        let Some(mut active) = self.ai.running.take() else {
            return;
        };
        if !matches!(active.phase, FilePhase::Writing)
            || self.agent_session() != Some(active.session_id)
            || active.run_id != self.ai.run_id
        {
            self.stop_ai_run(cx);
            return;
        }
        let mtime = match result {
            Err(problem) => {
                self.finish_native(active, Err(problem.message().into()), cx);
                return;
            }
            Ok(mtime) => mtime,
        };
        self.browse_ticket += 1;
        active.ticket = self.browse_ticket;
        active.phase = FilePhase::Verify(mtime);
        let req = Request::ReadFile(
            active.session_id,
            active.ticket,
            active.item.action.description(),
        );
        self.start_request(active, req, cx);
    }

    fn verify_change(
        &mut self,
        active: &mut RunningExec,
        result: Result<TextFile, Problem>,
        mtime: Option<u32>,
    ) -> Result<String, String> {
        let file = result.map_err(|_| "服务器已返回写入成功，但未能回读，请手动核对。")?;
        let mismatch = "已提交写入，但回读的路径、内容或版本与预期不符，请手动核对。";
        if file.path != active.item.action.description() || mtime.is_none() || mtime != file.mtime {
            return Err(mismatch.into());
        }
        match &active.item.action {
            Action::Edit { old, new, .. } => {
                let before = active.item.original.take().ok_or(mismatch)?.content;
                if before.replacen(old, new, 1) != file.content {
                    return Err(mismatch.into());
                }
                self.ai.undo = Some(Undo {
                    card_id: active.item.card_id,
                    before,
                    after: file,
                });
                Ok("已保存修改并回读校验。".into())
            }
            Action::Restore(_) => {
                let backup = self.ai.undo.as_ref().ok_or(mismatch)?;
                if file.content != backup.before {
                    return Err(mismatch.into());
                }
                self.ai.undo = None;
                Ok("已恢复原文并回读校验。".into())
            }
            _ => Err(mismatch.into()),
        }
    }

    pub(super) fn prepare_undo(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.ai.pending() || self.agent_session().is_none() {
            return;
        }
        let Some(undo) = self.ai.undo.as_ref().filter(|u| u.card_id == id) else {
            return;
        };
        let path = undo.after.path.clone();
        let Some(mut reverse) = self.ai.card_mut(id).and_then(|card| card.diff.clone()) else {
            return;
        };
        self.ai.batch_size = 1;
        self.ai.retry = None;
        std::mem::swap(&mut reverse.before, &mut reverse.after);
        self.queue_action(
            None,
            Action::Restore(path),
            "将恢复到修改前的内容。如果文件已变化，回滚将中止。".into(),
            cx,
        );
        if let Some(AgentItem::Tool(card)) = self.ai.items.last_mut() {
            card.risk = RiskLevel::Modify;
            card.diff = Some(reverse);
        }
        self.pump_ai_tool_queue(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{Access, Action, ApiFormat, TextFile, file_page, preview};
    use serde_json::json;
    #[test]
    fn automatic_mode_does_not_rely_on_risk_badges() {
        assert!(Action::Metrics.can_auto_run());
        assert!(Action::Command("pwd".into()).can_auto_run());
        for cmd in [
            "pwd | whoami",
            "pwd; uptime",
            "pwd > x",
            "ls",
            "df -h /",
            "uname -a\n",
        ] {
            assert!(!Action::Command(cmd.into()).can_auto_run());
        }
        assert!(!Action::Restore("/config".into()).can_auto_run());
        assert!(
            !Action::parse("read_file", &json!({"path":"/file"}))
                .unwrap()
                .can_auto_run()
        );
    }

    #[test]
    fn tools_are_advertised_only_for_the_correct_target() {
        assert!(Access::None.tools(ApiFormat::Responses).is_empty());
        for format in [ApiFormat::ChatCompletions, ApiFormat::Responses] {
            let remote = Access::Remote.tools(format);
            assert_eq!(remote.len(), 6);
            let local = Access::Local.tools(format);
            assert_eq!(local.len(), 2);
            for item in &local {
                let function = item.get("function").unwrap_or(item);
                assert!(matches!(
                    function["name"].as_str(),
                    Some("host_metrics" | "run_command")
                ));
            }
        }
        assert!(Action::parse("read_file", &json!({"path":"C:/my.txt"})).is_none());
        assert!(Action::parse("search_file", &json!({"path":"/a/../b","query":"x"})).is_none());
        assert!(
            Action::parse(
                "edit_file",
                &json!({"path":"/a","old_text":"[REDACTED]","new_text":"x"})
            )
            .is_none()
        );
        assert!(Action::parse("list_directory", &json!({"start":0})).is_none());
    }
    #[test]
    fn reading_pages_preserves_line_numbers_and_rejects_ambiguous_changes() {
        let f = TextFile {
            path: "/cfg".into(),
            content:
                "-----BEGIN PRIVATE KEY-----\nsecret\n-----END PRIVATE KEY-----\nport=80\nport=81\n"
                    .into(),
            mtime: Some(9),
        };
        let page = file_page(f.clone(), None, 2);
        assert!(!page.contains("secret"));
        assert!(page.contains("4: port=80"));
        assert!(preview(&f, "port", "x").is_err());
        let change = preview(&f, "80", "443").unwrap();
        assert_eq!(change.line, 4);
        assert_eq!(change.before, "port=80");
        assert_eq!(change.after, "port=443");
    }
}
