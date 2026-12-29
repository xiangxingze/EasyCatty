use super::*;
use gpui::ClipboardItem;
use gpui_component::input::Input;
use serde::{Deserialize, Serialize};
use std::{ffi::c_void, path::PathBuf, ptr};

pub const WIDTH: f32 = 420.;
const MAX_TOOL_ROUNDS: u8 = 6;
const TOOL_OUTPUT_MODEL_LIMIT: usize = 8 * 1024;
const TOOL_OUTPUT_UI_LIMIT: usize = 4 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ExecMode {
    #[default]
    Auto,
    Ask,
    Manual,
}

impl ExecMode {
    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::Ask,
            Self::Ask => Self::Manual,
            Self::Manual => Self::Auto,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Ask => "Ask",
            Self::Manual => "Manual",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Auto => "只读自动执行，变更/高危先确认",
            Self::Ask => "每条命令执行前先确认",
            Self::Manual => "仅输出命令，点击运行才执行",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiConfig {
    pub base_url: String,
    pub model: String,
    pub attach_context: bool,
    #[serde(default)]
    pub mode: ExecMode,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.openai.com/v1".into(),
            model: "gpt-4o-mini".into(),
            attach_context: true,
            mode: ExecMode::Auto,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RiskLevel {
    ReadOnly,
    Modify,
    Destructive,
}

impl RiskLevel {
    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnly => "只读",
            Self::Modify => "变更",
            Self::Destructive => "高危",
        }
    }

    pub fn colors(self) -> (u32, u32) {
        match self {
            Self::ReadOnly => (theme::p().success_text, theme::p().success_bg),
            Self::Modify => (theme::p().warn, theme::p().warn_bg),
            Self::Destructive => (theme::p().danger, theme::p().danger_bg),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolStatus {
    PendingApproval,
    Running,
    Done,
    Failed,
    Rejected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSuggestion {
    pub command: String,
    pub risk: RiskLevel,
    pub reason: &'static str,
}

#[derive(Clone, Debug)]
pub struct ToolCallCard {
    pub id: u64,
    pub command: String,
    pub reason: String,
    pub risk: RiskLevel,
    pub risk_note: &'static str,
    pub status: ToolStatus,
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i32>,
    pub truncated: bool,
    pub error: Option<String>,
    pub expanded: bool,
}

impl ToolCallCard {
    pub fn combined_output(&self) -> String {
        let mut out = String::new();
        let stdout = self.stdout.trim_start_matches(['\r', '\n']).trim_end();
        if !stdout.is_empty() {
            out.push_str(stdout);
        }
        let stderr = self.stderr.trim_start_matches(['\r', '\n']).trim_end();
        if !stderr.is_empty() {
            if !out.is_empty() {
                out.push_str("\n[stderr]\n");
            }
            out.push_str(stderr);
        }
        if let Some(err) = &self.error {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(err);
        }
        out
    }
}

#[derive(Clone, Debug)]
pub enum AgentItem {
    User(String),
    Assistant {
        text: String,
        commands: Vec<CommandSuggestion>,
    },
    Tool(ToolCallCard),
}

#[derive(Clone, Debug)]
pub struct QueuedTool {
    pub card_id: u64,
    pub tool_call_id: String,
    pub command: String,
    pub risk: RiskLevel,
}

#[derive(Clone, Debug)]
pub struct RunningExec {
    pub ticket: u64,
    pub session_id: SessionId,
    pub card_id: u64,
    pub tool_call_id: String,
    pub run_id: u64,
    pub ad_hoc: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LlmToolCall {
    pub id: String,
    pub command: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LlmTurn {
    pub content: String,
    pub tool_calls: Vec<LlmToolCall>,
}

pub struct AiState {
    pub config: AiConfig,
    pub has_key: bool,
    pub settings_open: bool,
    pub busy: bool,
    pub thinking: bool,
    pub notice: Option<String>,
    pub error: Option<String>,
    pub items: Vec<AgentItem>,
    pub llm_history: Vec<serde_json::Value>,
    pub queue: Vec<QueuedTool>,
    pub running: Option<RunningExec>,
    pub run_id: u64,
    pub next_card_id: u64,
    pub next_exec_ticket: u64,
    pub rounds: u8,
    pub online_run: bool,
    pub prompt: Entity<InputState>,
    pub base_url: Entity<InputState>,
    pub model: Entity<InputState>,
    pub api_key: Entity<InputState>,
}

fn config_path() -> Option<PathBuf> {
    library::Library::local_dir()
        .ok()
        .map(|d| d.join("ai_config.json"))
}

fn key_path() -> Option<PathBuf> {
    library::Library::local_dir()
        .ok()
        .map(|d| d.join("ai_key.dpapi"))
}

fn load_config() -> AiConfig {
    config_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_config_file(cfg: &AiConfig) -> Result<(), String> {
    let path = config_path().ok_or_else(|| "无法定位本地配置目录。".to_owned())?;
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|_| "序列化配置失败。".to_owned())?;
    std::fs::write(path, json).map_err(|_| "保存 AI 配置文件失败。".to_owned())
}

fn load_api_key() -> Option<String> {
    let bytes = std::fs::read(key_path()?).ok()?;
    vault::open_named("ai-api-key", &bytes).ok()
}

fn save_api_key(key: &str) -> Result<(), String> {
    let path = key_path().ok_or_else(|| "无法定位本地凭据目录。".to_owned())?;
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let sealed = vault::seal_named("ai-api-key", key).map_err(|e| e.to_owned())?;
    std::fs::write(path, sealed).map_err(|_| "保存 DPAPI 加密密钥失败。".to_owned())
}

fn clear_api_key() {
    if let Some(path) = key_path() {
        let _ = std::fs::remove_file(path);
    }
}

fn is_local_endpoint(url: &str) -> bool {
    url.starts_with("http://127.0.0.1") || url.starts_with("http://localhost")
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    for ch in text.chars() {
        if count >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
        count += 1;
    }
    out
}

fn truncate_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n...[output truncated]", &text[..end])
}

impl AiState {
    pub fn new(window: &mut Window, cx: &mut Context<EasyCatty>) -> Self {
        let config = load_config();
        let has_key = key_path().is_some_and(|p| p.exists());
        let prompt =
            cx.new(|cx| InputState::new(window, cx).placeholder("输入运维任务，按 Enter 执行…"));
        cx.subscribe_in(
            &prompt,
            window,
            |ui, _, ev: &gpui_component::input::InputEvent, w, cx| {
                if matches!(ev, gpui_component::input::InputEvent::PressEnter { .. }) {
                    ui.send_ai_prompt(None, cx);
                    ui.ai.prompt.update(cx, |s, cx| s.set_value("", w, cx));
                }
            },
        )
        .detach();
        let base_url = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(config.base_url.clone())
                .placeholder("https://api.openai.com/v1 或 http://127.0.0.1:11434/v1")
        });
        let model = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(config.model.clone())
                .placeholder("gpt-4o-mini / deepseek-chat / qwen2.5-coder")
        });
        let api_key = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(if has_key {
                    "已通过本机 DPAPI 加密保存（留空保留）"
                } else {
                    "sk-...（留空时可使用本机 Ollama 或内置巡检）"
                })
        });
        Self {
            config,
            has_key,
            settings_open: false,
            busy: false,
            thinking: false,
            notice: None,
            error: None,
            items: Vec::new(),
            llm_history: Vec::new(),
            queue: Vec::new(),
            running: None,
            run_id: 0,
            next_card_id: 0,
            next_exec_ticket: 0,
            rounds: 0,
            online_run: false,
            prompt,
            base_url,
            model,
            api_key,
        }
    }

    pub fn online_ready(&self) -> bool {
        self.has_key || is_local_endpoint(&self.config.base_url)
    }

    fn card_mut(&mut self, card_id: u64) -> Option<&mut ToolCallCard> {
        self.items.iter_mut().find_map(|item| match item {
            AgentItem::Tool(card) if card.id == card_id => Some(card),
            _ => None,
        })
    }
}

pub fn redact_sensitive(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_private_key = false;
    for line in input.lines() {
        if line.contains("BEGIN") && line.contains("PRIVATE KEY") {
            in_private_key = true;
            out.push_str("[REDACTED PRIVATE KEY]\n");
            continue;
        }
        if in_private_key {
            if line.contains("END") && line.contains("PRIVATE KEY") {
                in_private_key = false;
            }
            continue;
        }
        let mut cleaned = String::with_capacity(line.len());
        for token in line.split_inclusive(char::is_whitespace) {
            let trimmed = token.trim();
            let ws = &token[trimmed.len()..];
            let low = trimmed.to_ascii_lowercase();
            let redacted = if trimmed.starts_with("sk-")
                || trimmed.starts_with("ghp_")
                || trimmed.starts_with("AKIA")
                || trimmed.starts_with("glpat-")
            {
                "[REDACTED_KEY]".to_owned()
            } else if let Some(pos) = low.find('=').or_else(|| low.find(':')) {
                let key = low[..pos].trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_');
                if matches!(
                    key,
                    "password"
                        | "passwd"
                        | "passphrase"
                        | "secret"
                        | "api_key"
                        | "apikey"
                        | "token"
                        | "access_token"
                        | "authorization"
                ) {
                    format!("{}=[REDACTED]", &trimmed[..pos])
                } else {
                    trimmed.to_owned()
                }
            } else {
                trimmed.to_owned()
            };
            cleaned.push_str(&redacted);
            cleaned.push_str(ws);
        }
        let cleaned = scrub_bearer(&cleaned);
        out.push_str(&cleaned);
        out.push('\n');
    }
    out
}

fn scrub_bearer(line: &str) -> String {
    let mut result = line.to_owned();
    loop {
        let low = result.to_ascii_lowercase();
        let Some(idx) = low.find("bearer ") else {
            break;
        };
        let after = idx + 7;
        let rest = &result[after..];
        if rest.starts_with("[REDACTED]") {
            break;
        }
        let end = rest
            .find(char::is_whitespace)
            .map(|p| after + p)
            .unwrap_or(result.len());
        result.replace_range(after..end, "[REDACTED]");
    }
    result
}

pub fn build_sanitized_context(frame: &Screen) -> (String, usize) {
    let lines: Vec<&str> = frame
        .lines
        .iter()
        .map(|s| s.trim_end())
        .filter(|s| !s.is_empty())
        .collect();
    let take_from = lines.len().saturating_sub(36);
    let slice = &lines[take_from..];
    let joined = slice.join("\n");
    (redact_sensitive(&joined), slice.len())
}

pub fn classify_risk(command: &str) -> (RiskLevel, &'static str) {
    let low = command.to_ascii_lowercase();
    let destructive = [
        "rm -rf",
        "rm -fr",
        "mkfs",
        "dd if=",
        "shutdown",
        "reboot",
        "poweroff",
        "chmod 777",
        "> /dev/",
        "iptables -f",
        "drop table",
        "drop database",
        "remove-item -recurse -force",
        "stop-computer",
        "restart-computer",
        "| sh",
        "| bash",
        "| iex",
    ];
    if destructive.iter().any(|p| low.contains(p)) {
        return (RiskLevel::Destructive, "删除/重启/管道执行等高危操作");
    }
    let modify = [
        "systemctl restart",
        "systemctl stop",
        "systemctl disable",
        "service ",
        "kill ",
        "pkill ",
        "stop-process",
        "stop-service",
        "restart-service",
        "apt ",
        "yum ",
        "dnf ",
        "chmod ",
        "chown ",
        "mv ",
        "rm ",
        "remove-item",
        "sed -i",
        "tee ",
        "docker stop",
        "docker rm",
        "kubectl apply",
        "kubectl delete",
    ];
    if modify.iter().any(|p| low.contains(p)) {
        return (RiskLevel::Modify, "会修改系统配置或服务运行状态");
    }
    (RiskLevel::ReadOnly, "只读检查命令")
}

pub fn extract_commands(markdown: &str) -> Vec<CommandSuggestion> {
    let mut out = Vec::new();
    let mut in_block = false;
    let mut is_shell = false;
    let mut buf = Vec::new();
    for line in markdown.lines() {
        let trimmed = line.trim();
        if let Some(lang) = trimmed.strip_prefix("```") {
            if !in_block {
                let lang = lang.trim().to_ascii_lowercase();
                is_shell = matches!(
                    lang.as_str(),
                    "" | "sh" | "bash" | "zsh" | "shell" | "powershell" | "ps1" | "cmd"
                );
                in_block = true;
                buf.clear();
            } else {
                if is_shell {
                    let cmd = buf
                        .iter()
                        .map(|s: &String| s.trim())
                        .filter(|s| !s.is_empty() && !s.starts_with('#'))
                        .map(|s| s.strip_prefix("$ ").unwrap_or(s))
                        .collect::<Vec<_>>()
                        .join(" && ");
                    if !cmd.is_empty() {
                        let (risk, reason) = classify_risk(&cmd);
                        out.push(CommandSuggestion {
                            command: cmd,
                            risk,
                            reason,
                        });
                    }
                }
                in_block = false;
                buf.clear();
            }
            continue;
        }
        if in_block {
            buf.push(line.to_owned());
        }
    }
    out
}

pub fn build_local_ops_plan(
    prompt: &str,
    context: &str,
    is_windows_local: bool,
) -> (String, Vec<(String, String)>) {
    let combined = format!(
        "{}\n{}",
        prompt.to_ascii_lowercase(),
        context.to_ascii_lowercase()
    );
    let mut steps: Vec<(String, String)> = Vec::new();
    let mut focus = Vec::new();

    if combined.contains("健康")
        || combined.contains("巡检")
        || combined.contains("uptime")
        || combined.contains("负载")
    {
        focus.push("系统概况与资源水位");
        if is_windows_local {
            steps.push((
                "Get-CimInstance Win32_OperatingSystem | Select-Object CSName,Caption,LastBootUpTime,@{N='FreeMemGB';E={[math]::Round($_.FreePhysicalMemory/1MB,2)}},@{N='TotalMemGB';E={[math]::Round($_.TotalVisibleMemorySize/1MB,2)}} | Format-List".into(),
                "读取系统版本、启动时间与物理内存".into(),
            ));
            steps.push((
                "Get-PSDrive -PSProvider FileSystem | Select-Object Name,@{N='UsedGB';E={[math]::Round($_.Used/1GB,1)}},@{N='FreeGB';E={[math]::Round($_.Free/1GB,1)}} | Format-Table -AutoSize".into(),
                "统计磁盘分区使用情况".into(),
            ));
        } else {
            steps.push((
                "uname -a && uptime && free -h && df -hT | head -n 15".into(),
                "采集内核、负载、内存与磁盘水位".into(),
            ));
        }
    }

    if combined.contains("端口")
        || combined.contains("进程")
        || combined.contains("port")
        || combined.contains("address already in use")
        || combined.contains("listen")
        || combined.contains("cpu")
    {
        focus.push("监听端口与高占用进程");
        if is_windows_local {
            steps.push((
                "Get-NetTCPConnection -State Listen | Select-Object -First 12 LocalAddress,LocalPort,OwningProcess | Sort-Object LocalPort | Format-Table -AutoSize".into(),
                "列出当前 TCP 监听端口与 PID".into(),
            ));
            steps.push((
                "Get-Process | Sort-Object CPU -Descending | Select-Object -First 8 Name,Id,@{N='CPU_s';E={[math]::Round($_.CPU,1)}},@{N='MemMB';E={[math]::Round($_.WorkingSet64/1MB,1)}} | Format-Table -AutoSize".into(),
                "按 CPU 占用列出前 8 个进程".into(),
            ));
        } else {
            steps.push((
                "(ss -tulpn 2>/dev/null || netstat -tulpn 2>/dev/null) | head -n 20".into(),
                "列出当前监听端口与进程".into(),
            ));
            steps.push((
                "ps -eo pid,ppid,comm,%cpu,%mem --sort=-%cpu | head -n 12".into(),
                "按 CPU 列出高占用进程".into(),
            ));
        }
    }

    if combined.contains("磁盘")
        || combined.contains("内存")
        || combined.contains("disk")
        || combined.contains("no space")
        || combined.contains("oom")
        || combined.contains("排行")
    {
        focus.push("磁盘容量与内存排行");
        if is_windows_local {
            steps.push((
                "Get-PSDrive -PSProvider FileSystem | Select-Object Name,@{N='UsedGB';E={[math]::Round($_.Used/1GB,1)}},@{N='FreeGB';E={[math]::Round($_.Free/1GB,1)}} | Format-Table -AutoSize".into(),
                "统计各盘已用与剩余空间".into(),
            ));
            steps.push((
                "Get-Process | Sort-Object WorkingSet64 -Descending | Select-Object -First 10 Name,Id,@{N='MemMB';E={[math]::Round($_.WorkingSet64/1MB,1)}} | Format-Table -AutoSize".into(),
                "按内存占用列出前 10 个进程".into(),
            ));
        } else {
            steps.push((
                "df -hT && df -ih | head -n 15".into(),
                "检查挂载点容量与 inode 使用率".into(),
            ));
            steps.push((
                "free -h && ps -eo pid,ppid,comm,%mem,%cpu --sort=-%mem | head -n 12".into(),
                "检查内存余量与高内存进程".into(),
            ));
        }
    }

    if combined.contains("报错")
        || combined.contains("error")
        || combined.contains("failed")
        || combined.contains("fatal")
        || combined.contains("timeout")
        || combined.contains("connection refused")
        || combined.contains("服务")
    {
        focus.push("服务状态与近期错误日志");
        if is_windows_local {
            steps.push((
                "Get-WinEvent -LogName Application -MaxEvents 8 -ErrorAction SilentlyContinue | Where-Object {$_.Level -le 3} | Select-Object TimeCreated,ProviderName,LevelDisplayName,Message | Format-List".into(),
                "读取最近应用层错误/警告事件".into(),
            ));
        } else {
            steps.push((
                "systemctl --failed --no-pager 2>/dev/null; journalctl -p err -n 20 --no-pager 2>/dev/null || dmesg | tail -n 20".into(),
                "检查失败服务与最近错误日志".into(),
            ));
        }
    }

    if steps.is_empty() {
        focus.push("基础环境快照");
        if is_windows_local {
            steps.push((
                "Get-CimInstance Win32_OperatingSystem | Select-Object CSName,Caption,LastBootUpTime | Format-List".into(),
                "读取主机基本信息".into(),
            ));
            steps.push((
                "Get-Process | Sort-Object WorkingSet64 -Descending | Select-Object -First 8 Name,Id,@{N='MemMB';E={[math]::Round($_.WorkingSet64/1MB,1)}} | Format-Table -AutoSize".into(),
                "查看内存占用前 8 的进程".into(),
            ));
        } else {
            steps.push((
                "uname -a && uptime && free -h && df -h /".into(),
                "采集主机基础运行状态".into(),
            ));
        }
    }

    // Deduplicate commands while preserving order.
    let mut unique = Vec::new();
    for (cmd, reason) in steps {
        if !unique.iter().any(|(c, _)| c == &cmd) {
            unique.push((cmd, reason));
        }
    }
    let summary = format!(
        "本地巡检已就绪（{}），共 {} 条只读命令。配置模型 API Key 后可开启多轮自主排障。",
        focus.join("、"),
        unique.len()
    );
    (summary, unique)
}

pub fn parse_endpoint(base_url: &str) -> Result<(bool, String, u16, String), String> {
    let url = base_url.trim().trim_end_matches('/');
    let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("Base URL 必须以 https:// 或 http:// 开头。".into());
    };
    let (authority, raw_path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err("Base URL 主机格式无效。".into());
    }
    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        let port = p
            .parse::<u16>()
            .map_err(|_| "Base URL 端口号无效。".to_owned())?;
        (h.to_owned(), port)
    } else {
        (authority.to_owned(), if secure { 443 } else { 80 })
    };
    let path = if raw_path.ends_with("/chat/completions") {
        raw_path.to_owned()
    } else {
        format!("{raw_path}/chat/completions")
    };
    Ok((secure, host, port, path))
}

pub fn parse_llm_turn(val: &serde_json::Value) -> Result<LlmTurn, String> {
    let msg = val
        .pointer("/choices/0/message")
        .ok_or_else(|| "模型响应缺少 choices[0].message 字段。".to_owned())?;
    let content = msg
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_owned();
    let mut tool_calls = Vec::new();
    if let Some(arr) = msg.get("tool_calls").and_then(|v| v.as_array()) {
        for (idx, tc) in arr.iter().enumerate() {
            let name = tc
                .pointer("/function/name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if name != "run_command" {
                continue;
            }
            let id = tc
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| format!("call_{idx}"));
            let raw_args = tc.pointer("/function/arguments");
            let args_val = match raw_args {
                Some(serde_json::Value::String(s)) => {
                    serde_json::from_str::<serde_json::Value>(s).unwrap_or(serde_json::Value::Null)
                }
                Some(v) => v.clone(),
                None => serde_json::Value::Null,
            };
            let command = args_val
                .get("command")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_owned();
            if command.is_empty() {
                continue;
            }
            let reason = args_val
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_owned();
            tool_calls.push(LlmToolCall {
                id,
                command,
                reason,
            });
        }
    }
    if content.is_empty() && tool_calls.is_empty() {
        return Err("模型返回空内容且未调用工具。".into());
    }
    Ok(LlmTurn {
        content,
        tool_calls,
    })
}

#[link(name = "winhttp")]
unsafe extern "system" {
    fn WinHttpOpen(
        agent: *const u16,
        access_type: u32,
        proxy_name: *const u16,
        proxy_bypass: *const u16,
        flags: u32,
    ) -> *mut c_void;
    fn WinHttpSetTimeouts(
        handle: *mut c_void,
        resolve: i32,
        connect: i32,
        send: i32,
        receive: i32,
    ) -> i32;
    fn WinHttpConnect(
        session: *mut c_void,
        server_name: *const u16,
        port: u16,
        reserved: u32,
    ) -> *mut c_void;
    fn WinHttpOpenRequest(
        connect: *mut c_void,
        verb: *const u16,
        object_name: *const u16,
        version: *const u16,
        referrer: *const u16,
        accept_types: *const *const u16,
        flags: u32,
    ) -> *mut c_void;
    fn WinHttpAddRequestHeaders(
        request: *mut c_void,
        headers: *const u16,
        headers_len: u32,
        modifiers: u32,
    ) -> i32;
    fn WinHttpSendRequest(
        request: *mut c_void,
        headers: *const u16,
        headers_len: u32,
        optional: *const c_void,
        optional_len: u32,
        total_len: u32,
        context: usize,
    ) -> i32;
    fn WinHttpReceiveResponse(request: *mut c_void, reserved: *mut c_void) -> i32;
    fn WinHttpQueryHeaders(
        request: *mut c_void,
        info_level: u32,
        name: *const u16,
        buffer: *mut c_void,
        buffer_len: *mut u32,
        index: *mut u32,
    ) -> i32;
    fn WinHttpReadData(
        request: *mut c_void,
        buffer: *mut c_void,
        to_read: u32,
        read: *mut u32,
    ) -> i32;
    fn WinHttpCloseHandle(handle: *mut c_void) -> i32;
}

struct WinHttpGuard(*mut c_void);
impl Drop for WinHttpGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn call_openai_agent_turn(
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    messages: &[serde_json::Value],
    allow_tools: bool,
) -> Result<LlmTurn, String> {
    let (secure, host, port, path) = parse_endpoint(base_url)?;
    let mut payload = serde_json::json!({
        "model": model,
        "temperature": 0.2,
        "messages": messages,
    });
    if allow_tools {
        payload["tools"] = serde_json::json!([
            {
                "type": "function",
                "function": {
                    "name": "run_command",
                    "description": "在当前活动 SSH 主机或本机终端执行单条 shell 命令并返回真实 stdout、stderr 与退出码。",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "command": {
                                "type": "string",
                                "description": "要执行的单行命令（Linux 使用 sh/bash，Windows 本机终端使用 PowerShell）。"
                            },
                            "reason": {
                                "type": "string",
                                "description": "一句话说明执行这条命令的目的。"
                            }
                        },
                        "required": ["command"]
                    }
                }
            }
        ]);
        payload["tool_choice"] = serde_json::json!("auto");
    }
    let body = serde_json::to_vec(&payload).map_err(|_| "构造请求失败。".to_owned())?;

    let agent_w = wide("EasyCatty/2.0");
    let host_w = wide(&host);
    let verb_w = wide("POST");
    let path_w = wide(&path);
    let mut hdrs = String::from("Content-Type: application/json\r\n");
    if let Some(key) = api_key
        && !key.trim().is_empty()
    {
        hdrs.push_str(&format!("Authorization: Bearer {}\r\n", key.trim()));
    }
    let hdrs_w = wide(&hdrs);

    unsafe {
        let session = WinHttpGuard(WinHttpOpen(
            agent_w.as_ptr(),
            4,
            ptr::null(),
            ptr::null(),
            0,
        ));
        if session.0.is_null() {
            return Err("初始化 WinHTTP 失败。".into());
        }
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 20_000, 60_000);
        let conn = WinHttpGuard(WinHttpConnect(session.0, host_w.as_ptr(), port, 0));
        if conn.0.is_null() {
            return Err("无法连接模型服务端点。".into());
        }
        let flags = if secure { 0x0080_0000 } else { 0 };
        let req = WinHttpGuard(WinHttpOpenRequest(
            conn.0,
            verb_w.as_ptr(),
            path_w.as_ptr(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            flags,
        ));
        if req.0.is_null() {
            return Err("创建 HTTP 请求失败。".into());
        }
        WinHttpAddRequestHeaders(req.0, hdrs_w.as_ptr(), u32::MAX, 0xA000_0000);
        if WinHttpSendRequest(
            req.0,
            ptr::null(),
            0,
            body.as_ptr().cast(),
            body.len() as u32,
            body.len() as u32,
            0,
        ) == 0
        {
            return Err("发送模型请求失败，请检查网络、代理或 Base URL。".into());
        }
        if WinHttpReceiveResponse(req.0, ptr::null_mut()) == 0 {
            return Err("等待模型响应超时或连接中断。".into());
        }
        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            req.0,
            19 | 0x2000_0000,
            ptr::null(),
            (&mut status as *mut u32).cast(),
            &mut status_len,
            ptr::null_mut(),
        );
        let mut resp = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let mut read: u32 = 0;
            if WinHttpReadData(
                req.0,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &mut read,
            ) == 0
            {
                break;
            }
            if read == 0 {
                break;
            }
            let remain = (512 * 1024usize).saturating_sub(resp.len());
            if remain == 0 {
                break;
            }
            resp.extend_from_slice(&chunk[..(read as usize).min(remain)]);
        }
        if !(200..300).contains(&status) {
            return Err(format!(
                "模型接口返回 HTTP {status}，请检查模型名与密钥权限。"
            ));
        }
        let val: serde_json::Value =
            serde_json::from_slice(&resp).map_err(|_| "模型响应不是有效的 JSON。".to_owned())?;
        parse_llm_turn(&val)
    }
}

fn agent_system_prompt(target_label: &str, is_windows_local: bool, mode: ExecMode) -> String {
    let shell_env = if is_windows_local {
        "Windows 本机 PowerShell（无交互子进程）"
    } else {
        "远端 SSH Linux/Unix Shell（独立 exec 通道）"
    };
    let mode_rule = match mode {
        ExecMode::Manual => {
            "当前为 Manual 模式，不可自动执行命令；请直接给出可执行命令并放入 ```sh 或 ```powershell 代码块。"
        }
        ExecMode::Ask | ExecMode::Auto => {
            "需要实机信息时直接调用 run_command 获取真实输出，不要猜测主机状态；拿到结果后用简洁中文直接给出结论和后续操作。"
        }
    };
    format!(
        "你是 EasyCatty 内置的运维与开发 Agent。当前连接目标：{target_label}，执行环境：{shell_env}。{mode_rule} 回复直接干练，优先排查根因并基于真实命令输出下结论。"
    )
}

impl EasyCatty {
    fn active_session_info(&self) -> Option<(SessionId, String, bool)> {
        let sid = self.active?;
        let tab = self.tabs.iter().find(|t| t.id == sid)?;
        if tab.local {
            return Some((sid, "本地终端".into(), true));
        }
        let label = tab
            .connection
            .as_ref()
            .map(|c| {
                if c.target.port == 22 {
                    format!("{}@{}", c.target.user, c.target.host)
                } else {
                    format!("{}@{}:{}", c.target.user, c.target.host, c.target.port)
                }
            })
            .unwrap_or_else(|| format!("会话 #{sid}"));
        Some((sid, label, false))
    }

    pub fn toggle_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ai_visible = !self.ai_visible;
        if self.ai_visible {
            self.snippets_visible = false;
            self.monitor_visible = false;
            self.monitor.generation += 1;
            self.ai.prompt.update(cx, |s, cx| s.focus(window, cx));
        } else {
            self.focus.focus(window);
        }
        self.last_size = None;
        self.split_sizes.clear();
        cx.notify();
    }

    pub fn clear_ai_chat(&mut self, cx: &mut Context<Self>) {
        self.stop_ai_run(cx);
        self.ai.items.clear();
        self.ai.llm_history.clear();
        self.ai.error = None;
        self.ai.notice = None;
        cx.notify();
    }

    pub fn cycle_ai_mode(&mut self, cx: &mut Context<Self>) {
        self.ai.config.mode = self.ai.config.mode.next();
        let _ = save_config_file(&self.ai.config);
        self.ai.notice = Some(format!(
            "已切换为 {} 模式：{}",
            self.ai.config.mode.label(),
            self.ai.config.mode.description()
        ));
        cx.notify();
    }

    pub fn save_ai_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let base_url = self.ai.base_url.read(cx).value().trim().to_owned();
        let model = self.ai.model.read(cx).value().trim().to_owned();
        let key = self.ai.api_key.read(cx).value().trim().to_owned();
        if let Err(e) = parse_endpoint(&base_url) {
            self.ai.error = Some(e);
            cx.notify();
            return;
        }
        if model.is_empty() {
            self.ai.error = Some("请填写模型名称。".into());
            cx.notify();
            return;
        }
        self.ai.config.base_url = base_url;
        self.ai.config.model = model;
        if let Err(e) = save_config_file(&self.ai.config) {
            self.ai.error = Some(e);
            cx.notify();
            return;
        }
        if !key.is_empty() {
            if let Err(e) = save_api_key(&key) {
                self.ai.error = Some(e);
                cx.notify();
                return;
            }
            self.ai.has_key = true;
            self.ai
                .api_key
                .update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.ai.error = None;
        self.ai.settings_open = false;
        self.ai.notice = Some("Agent 模型配置已保存。".into());
        cx.notify();
    }

    pub fn insert_ai_command(
        &mut self,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sid) = self.active else {
            self.ai.error = Some("当前没有活动终端会话。".into());
            cx.notify();
            return;
        };
        let clean = command.replace(['\r', '\n'], " ").trim().to_owned();
        if clean.is_empty() {
            return;
        }
        let _ = self
            .requests
            .try_send(Request::Key(sid, protocol::Input::Text(clean)));
        self.ai.notice = Some("命令已填入当前终端（未按回车）。".into());
        self.focus.focus(window);
        cx.notify();
    }

    pub fn stop_ai_run(&mut self, cx: &mut Context<Self>) {
        self.ai.run_id += 1;
        if let Some(running) = self.ai.running.take()
            && let Some(card) = self.ai.card_mut(running.card_id)
        {
            card.status = ToolStatus::Failed;
            card.error = Some("已手动停止等待该命令。".into());
            card.expanded = true;
        }
        let queued: Vec<QueuedTool> = self.ai.queue.drain(..).collect();
        for q in queued {
            if let Some(card) = self.ai.card_mut(q.card_id)
                && card.status == ToolStatus::PendingApproval
            {
                card.status = ToolStatus::Rejected;
            }
        }
        self.ai.busy = false;
        self.ai.thinking = false;
        cx.notify();
    }

    pub fn send_ai_prompt(&mut self, override_text: Option<&str>, cx: &mut Context<Self>) {
        let text = override_text
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| self.ai.prompt.read(cx).value().trim().to_owned());
        if text.is_empty() {
            return;
        }
        let Some((_, target_label, is_windows_local)) = self.active_session_info() else {
            self.ai.error = Some("请先打开本机终端或 SSH 会话后再执行 Agent 任务。".into());
            cx.notify();
            return;
        };

        if self.ai.busy || self.ai.running.is_some() || !self.ai.queue.is_empty() {
            self.stop_ai_run(cx);
        }
        self.ai.run_id += 1;
        self.ai.rounds = 0;
        self.ai.error = None;
        self.ai.notice = None;
        self.ai.items.push(AgentItem::User(text.clone()));

        let context = match &self.page {
            Page::Terminal(frame) if self.ai.config.attach_context => {
                build_sanitized_context(frame).0
            }
            _ => String::new(),
        };

        if self.ai.online_ready() {
            self.ai.online_run = true;
            let sys = agent_system_prompt(&target_label, is_windows_local, self.ai.config.mode);
            if self.ai.llm_history.is_empty() {
                self.ai
                    .llm_history
                    .push(serde_json::json!({ "role": "system", "content": sys }));
            } else if let Some(first) = self.ai.llm_history.first_mut() {
                *first = serde_json::json!({ "role": "system", "content": sys });
            }
            let user_content = if context.trim().is_empty() {
                text
            } else {
                format!("{text}\n\n[当前终端屏幕脱敏上下文]\n```\n{context}\n```")
            };
            self.ai
                .llm_history
                .push(serde_json::json!({ "role": "user", "content": user_content }));
            self.spawn_llm_turn(cx);
        } else {
            self.ai.online_run = false;
            let (summary, plan) = build_local_ops_plan(&text, &context, is_windows_local);
            if self.ai.config.mode == ExecMode::Manual {
                let commands = plan
                    .into_iter()
                    .map(|(cmd, _)| {
                        let (risk, reason) = classify_risk(&cmd);
                        CommandSuggestion {
                            command: cmd,
                            risk,
                            reason,
                        }
                    })
                    .collect();
                self.ai.items.push(AgentItem::Assistant {
                    text: summary,
                    commands,
                });
                cx.notify();
                return;
            }
            self.ai.items.push(AgentItem::Assistant {
                text: summary,
                commands: Vec::new(),
            });
            for (idx, (cmd, reason)) in plan.into_iter().enumerate() {
                self.enqueue_tool_call(format!("local-{}", idx + 1), cmd, reason);
            }
            self.pump_ai_tool_queue(cx);
        }
    }

    fn enqueue_tool_call(&mut self, tool_call_id: String, command: String, reason: String) {
        self.ai.next_card_id += 1;
        let card_id = self.ai.next_card_id;
        let (risk, risk_note) = classify_risk(&command);
        self.ai.items.push(AgentItem::Tool(ToolCallCard {
            id: card_id,
            command: command.clone(),
            reason,
            risk,
            risk_note,
            status: ToolStatus::PendingApproval,
            stdout: String::new(),
            stderr: String::new(),
            exit_code: None,
            truncated: false,
            error: None,
            expanded: false,
        }));
        self.ai.queue.push(QueuedTool {
            card_id,
            tool_call_id,
            command,
            risk,
        });
    }

    fn spawn_llm_turn(&mut self, cx: &mut Context<Self>) {
        if self.ai.rounds >= MAX_TOOL_ROUNDS {
            self.ai.busy = false;
            self.ai.thinking = false;
            self.ai.notice = Some("已达到单次 6 轮命令调用上限，请继续补充指令。".into());
            cx.notify();
            return;
        }
        self.ai.rounds += 1;
        self.ai.busy = true;
        self.ai.thinking = true;
        let run_id = self.ai.run_id;
        let base_url = self.ai.config.base_url.clone();
        let model = self.ai.config.model.clone();
        let messages = self.ai.llm_history.clone();
        let allow_tools = self.ai.config.mode != ExecMode::Manual;
        let api_key = load_api_key();

        let job = cx.background_spawn(async move {
            call_openai_agent_turn(
                &base_url,
                &model,
                api_key.as_deref(),
                &messages,
                allow_tools,
            )
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |ui, cx| {
                if ui.ai.run_id != run_id {
                    return;
                }
                ui.ai.thinking = false;
                match result {
                    Ok(turn) => ui.handle_llm_turn(turn, cx),
                    Err(err) => {
                        ui.ai.busy = false;
                        ui.ai.error = Some(err);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn handle_llm_turn(&mut self, turn: LlmTurn, cx: &mut Context<Self>) {
        let mut assistant_msg = serde_json::json!({
            "role": "assistant",
            "content": if turn.content.is_empty() { serde_json::Value::Null } else { serde_json::Value::String(turn.content.clone()) }
        });
        if !turn.tool_calls.is_empty() {
            let calls: Vec<serde_json::Value> = turn
                .tool_calls
                .iter()
                .map(|tc| {
                    let args = serde_json::json!({
                        "command": tc.command,
                        "reason": tc.reason
                    })
                    .to_string();
                    serde_json::json!({
                        "id": tc.id,
                        "type": "function",
                        "function": {
                            "name": "run_command",
                            "arguments": args
                        }
                    })
                })
                .collect();
            assistant_msg["tool_calls"] = serde_json::Value::Array(calls);
        }
        self.ai.llm_history.push(assistant_msg);

        if !turn.content.is_empty() {
            let commands = if turn.tool_calls.is_empty() {
                extract_commands(&turn.content)
            } else {
                Vec::new()
            };
            self.ai.items.push(AgentItem::Assistant {
                text: turn.content,
                commands,
            });
        }

        if !turn.tool_calls.is_empty() && self.ai.config.mode != ExecMode::Manual {
            for tc in turn.tool_calls {
                self.enqueue_tool_call(tc.id, tc.command, tc.reason);
            }
            self.pump_ai_tool_queue(cx);
        } else {
            self.ai.busy = false;
            cx.notify();
        }
    }

    pub fn pump_ai_tool_queue(&mut self, cx: &mut Context<Self>) {
        if self.ai.running.is_some() {
            return;
        }
        if self.ai.queue.is_empty() {
            if self.ai.online_run {
                self.spawn_llm_turn(cx);
            } else {
                self.ai.busy = false;
                cx.notify();
            }
            return;
        }
        let needs_approval = match self.ai.config.mode {
            ExecMode::Ask => true,
            ExecMode::Auto => self.ai.queue[0].risk != RiskLevel::ReadOnly,
            ExecMode::Manual => true,
        };
        if needs_approval {
            let card_id = self.ai.queue[0].card_id;
            if let Some(card) = self.ai.card_mut(card_id) {
                card.status = ToolStatus::PendingApproval;
            }
            self.ai.busy = false;
            cx.notify();
            return;
        }
        let next = self.ai.queue.remove(0);
        self.dispatch_tool_exec(next, false, cx);
    }

    fn dispatch_tool_exec(&mut self, item: QueuedTool, ad_hoc: bool, cx: &mut Context<Self>) {
        let Some(sid) = self.active else {
            if let Some(card) = self.ai.card_mut(item.card_id) {
                card.status = ToolStatus::Failed;
                card.error = Some("当前终端会话已关闭，无法执行命令。".into());
                card.expanded = true;
            }
            if !ad_hoc && self.ai.online_run {
                self.ai.llm_history.push(serde_json::json!({
                    "role": "tool",
                    "tool_call_id": item.tool_call_id,
                    "content": "Error: no active terminal session."
                }));
            }
            self.ai.busy = false;
            cx.notify();
            return;
        };
        self.ai.next_exec_ticket += 1;
        let ticket = self.ai.next_exec_ticket;
        if let Some(card) = self.ai.card_mut(item.card_id) {
            card.status = ToolStatus::Running;
            card.error = None;
        }
        self.ai.running = Some(RunningExec {
            ticket,
            session_id: sid,
            card_id: item.card_id,
            tool_call_id: item.tool_call_id,
            run_id: self.ai.run_id,
            ad_hoc,
        });
        self.ai.busy = true;
        let _ = self
            .requests
            .try_send(Request::ExecCommand(sid, ticket, item.command));
        cx.notify();
    }

    pub fn approve_ai_tool(&mut self, card_id: u64, cx: &mut Context<Self>) {
        if self.ai.running.is_some() {
            return;
        }
        let Some(pos) = self.ai.queue.iter().position(|q| q.card_id == card_id) else {
            return;
        };
        let item = self.ai.queue.remove(pos);
        self.dispatch_tool_exec(item, false, cx);
    }

    pub fn reject_ai_tool(&mut self, card_id: u64, cx: &mut Context<Self>) {
        let Some(pos) = self.ai.queue.iter().position(|q| q.card_id == card_id) else {
            return;
        };
        let item = self.ai.queue.remove(pos);
        if let Some(card) = self.ai.card_mut(card_id) {
            card.status = ToolStatus::Rejected;
        }
        if self.ai.online_run {
            self.ai.llm_history.push(serde_json::json!({
                "role": "tool",
                "tool_call_id": item.tool_call_id,
                "content": "User skipped execution of this command."
            }));
        }
        self.pump_ai_tool_queue(cx);
    }

    pub fn run_ad_hoc_command(&mut self, command: String, cx: &mut Context<Self>) {
        if self.ai.running.is_some() {
            self.ai.notice = Some("已有命令正在执行，请等待完成或先停止。".into());
            cx.notify();
            return;
        }
        let clean = command.trim().to_owned();
        if clean.is_empty() {
            return;
        }
        self.ai.next_card_id += 1;
        let card_id = self.ai.next_card_id;
        let (risk, risk_note) = classify_risk(&clean);
        let tool_call_id = format!("manual-{card_id}");
        self.ai.items.push(AgentItem::Tool(ToolCallCard {
            id: card_id,
            command: clean.clone(),
            reason: "手动触发执行".into(),
            risk,
            risk_note,
            status: ToolStatus::Running,
            stdout: String::new(),
            stderr: String::new(),
            exit_code: None,
            truncated: false,
            error: None,
            expanded: true,
        }));
        self.dispatch_tool_exec(
            QueuedTool {
                card_id,
                tool_call_id,
                command: clean,
                risk,
            },
            true,
            cx,
        );
    }

    pub fn ai_command_result(
        &mut self,
        id: SessionId,
        ticket: u64,
        result: Result<protocol::ExecResult, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(running) = self.ai.running.as_ref() else {
            return;
        };
        if running.session_id != id || running.ticket != ticket {
            return;
        }
        let running = self.ai.running.take().unwrap();
        if running.run_id != self.ai.run_id {
            return;
        }
        let auto_expand = !self.ai.online_run || running.ad_hoc;
        let model_feedback = match result {
            Ok(res) => {
                let failed = res.exit_code.is_some_and(|code| code != 0);
                let code_str = res
                    .exit_code
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "unknown".into());
                let clean_stdout = redact_sensitive(&res.stdout);
                let clean_stderr = redact_sensitive(&res.stderr);
                if let Some(card) = self.ai.card_mut(running.card_id) {
                    card.stdout = res.stdout;
                    card.stderr = res.stderr;
                    card.exit_code = res.exit_code;
                    card.truncated = res.truncated;
                    card.status = if failed {
                        ToolStatus::Failed
                    } else {
                        ToolStatus::Done
                    };
                    card.expanded = auto_expand || failed;
                }
                let mut body = format!("exit_code={code_str}\n");
                if !clean_stdout.trim().is_empty() {
                    body.push_str("stdout:\n");
                    body.push_str(&truncate_bytes(&clean_stdout, TOOL_OUTPUT_MODEL_LIMIT));
                }
                if !clean_stderr.trim().is_empty() {
                    body.push_str("\nstderr:\n");
                    body.push_str(&truncate_bytes(&clean_stderr, TOOL_OUTPUT_MODEL_LIMIT / 2));
                }
                if res.truncated {
                    body.push_str("\n[note: raw output exceeded 64 KiB and was truncated]");
                }
                body
            }
            Err(err) => {
                if let Some(card) = self.ai.card_mut(running.card_id) {
                    card.status = ToolStatus::Failed;
                    card.error = Some(err.clone());
                    card.expanded = true;
                }
                format!("Execution error: {err}")
            }
        };

        if running.ad_hoc {
            self.ai.busy = false;
            cx.notify();
            return;
        }
        if self.ai.online_run {
            self.ai.llm_history.push(serde_json::json!({
                "role": "tool",
                "tool_call_id": running.tool_call_id,
                "content": model_feedback
            }));
        }
        self.pump_ai_tool_queue(cx);
    }

    fn toggle_tool_expand(&mut self, card_id: u64, cx: &mut Context<Self>) {
        if let Some(card) = self.ai.card_mut(card_id) {
            card.expanded = !card.expanded;
            cx.notify();
        }
    }

    #[inline(never)]
    fn ai_header(&self, online_ready: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::p();
        div()
            .h(px(44.))
            .px_3()
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(p.border_subtle))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(24.))
                            .h(px(24.))
                            .rounded_md()
                            .bg(rgba(p.accent_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icons::icon("sparkles", 13., p.accent_text)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.text))
                            .child("EasyCatty Agent"),
                    )
                    .child(theme::dot(if self.ai.busy {
                        p.accent
                    } else if online_ready {
                        p.success
                    } else {
                        p.info
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id("ai-new-chat")
                            .w(px(26.))
                            .h(px(26.))
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(p.elevated)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icons::icon("plus", 14., p.text_muted))
                            .on_click(cx.listener(|ui, _, _, cx| ui.clear_ai_chat(cx))),
                    )
                    .child(
                        div()
                            .id("ai-toggle-settings")
                            .w(px(26.))
                            .h(px(26.))
                            .rounded_md()
                            .cursor_pointer()
                            .when(self.ai.settings_open, |d| d.bg(rgb(p.elevated)))
                            .hover(|s| s.bg(rgb(p.elevated)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icons::icon("settings", 14., p.text_muted))
                            .on_click(cx.listener(|ui, _, _, cx| {
                                ui.ai.settings_open = !ui.ai.settings_open;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("ai-close-panel")
                            .w(px(26.))
                            .h(px(26.))
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(p.elevated)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icons::icon("win-close", 12., p.text_muted))
                            .on_click(cx.listener(|ui, _, w, cx| ui.toggle_ai(w, cx))),
                    ),
            )
            .into_any_element()
    }

    #[inline(never)]
    fn ai_settings_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::p();
        div()
            .mx_3()
            .mt_2()
            .p_3()
            .rounded_lg()
            .bg(rgb(p.surface))
            .border_1()
            .border_color(rgb(p.border))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .child("模型接口配置（OpenAI 兼容）"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(p.text_dim))
                            .child("Base URL"),
                    )
                    .child(Input::new(&self.ai.base_url)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(rgb(p.text_dim)).child("Model"))
                    .child(Input::new(&self.ai.model)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(p.text_dim))
                            .child("API Key（本机 DPAPI 加密保存）"),
                    )
                    .child(Input::new(&self.ai.api_key)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt_1()
                    .child(
                        div()
                            .id("ai-clear-key")
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(p.elevated)))
                            .text_xs()
                            .text_color(rgb(p.text_muted))
                            .child(if self.ai.has_key {
                                "清除密钥"
                            } else {
                                "未设置密钥"
                            })
                            .on_click(cx.listener(|ui, _, _, cx| {
                                if ui.ai.has_key {
                                    clear_api_key();
                                    ui.ai.has_key = false;
                                    ui.ai.notice =
                                        Some("已清除本地 API Key，切换为本地巡检模式。".into());
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .id("ai-cancel-settings")
                                    .px_2p5()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(p.elevated)))
                                    .text_xs()
                                    .text_color(rgb(p.text_muted))
                                    .child("收起")
                                    .on_click(cx.listener(|ui, _, _, cx| {
                                        ui.ai.settings_open = false;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("ai-save-settings")
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .bg(rgb(p.accent))
                                    .hover(|s| s.bg(rgb(p.accent_hover)))
                                    .cursor_pointer()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0xffffff))
                                    .child("保存")
                                    .on_click(
                                        cx.listener(|ui, _, w, cx| ui.save_ai_settings(w, cx)),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    #[inline(never)]
    fn ai_empty_welcome(&self, target_label: &str, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::p();
        let cards: [(&str, &str, &str, &str); 4] = [
            (
                "quick-health",
                "主机健康巡检",
                "检查系统版本、内存与磁盘水位",
                "执行主机健康巡检，检查系统版本、运行时间与负载",
            ),
            (
                "quick-ports",
                "端口与进程排查",
                "列出监听端口及高 CPU 进程",
                "排查当前监听端口和高占用进程",
            ),
            (
                "quick-disk",
                "磁盘与内存排行",
                "定位空间与内存占用 Top 10",
                "统计磁盘容量与内存占用排行前十的进程",
            ),
            (
                "quick-errors",
                "诊断当前报错",
                "结合终端输出与错误日志定位根因",
                "结合当前终端报错输出和错误日志排查根因",
            ),
        ];

        let make_card = |idx: usize, cx: &mut Context<Self>| {
            let (id, title, desc, prompt) = cards[idx];
            let prompt_owned = prompt.to_owned();
            div()
                .id(SharedString::from(id))
                .flex_1()
                .min_w_0()
                .p_3()
                .rounded_lg()
                .bg(rgb(p.surface))
                .border_1()
                .border_color(rgb(p.border_subtle))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(p.elevated)).border_color(rgb(p.border)))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.text))
                        .child(title),
                )
                .child(div().text_xs().text_color(rgb(p.text_dim)).child(desc))
                .on_click(cx.listener(move |ui, _, _, cx| {
                    ui.send_ai_prompt(Some(&prompt_owned), cx);
                }))
        };

        div()
            .flex_1()
            .px_4()
            .py_6()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(40.))
                            .h(px(40.))
                            .rounded_xl()
                            .bg(rgba(p.accent_bg))
                            .border_1()
                            .border_color(rgba(p.accent_border))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icons::icon("sparkles", 20., p.accent_text)),
                    )
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.text))
                            .child("EasyCatty Agent"),
                    )
                    .child(div().text_xs().text_color(rgb(p.text_muted)).child(format!(
                        "目标会话：{target_label} · 直接执行命令并读取真实输出"
                    ))),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .gap_2()
                            .child(make_card(0, cx))
                            .child(make_card(1, cx)),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .gap_2()
                            .child(make_card(2, cx))
                            .child(make_card(3, cx)),
                    ),
            )
            .into_any_element()
    }

    #[inline(never)]
    fn ai_prose_block(&self, text: &str) -> AnyElement {
        let p = theme::p();
        let mut col = div().flex().flex_col().gap_1();
        let mut in_code = false;
        for line in text.lines() {
            if line.trim_start().starts_with("```") {
                in_code = !in_code;
                continue;
            }
            if in_code || line.trim().is_empty() {
                continue;
            }
            col = col.child(
                div()
                    .text_xs()
                    .text_color(rgb(p.text))
                    .child(line.to_owned()),
            );
        }
        col.into_any_element()
    }

    #[inline(never)]
    fn ai_command_card(
        &self,
        key_prefix: String,
        cmd: &CommandSuggestion,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = theme::p();
        let (fg, bg) = cmd.risk.colors();
        let copy_cmd = cmd.command.clone();
        let insert_cmd = cmd.command.clone();
        let run_cmd = cmd.command.clone();

        div()
            .p_2p5()
            .rounded_lg()
            .bg(rgb(p.input_bg))
            .border_1()
            .border_color(rgb(p.border_subtle))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(theme::pill(cmd.risk.label(), fg, bg))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id(SharedString::from(format!("{key_prefix}-copy")))
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(p.elevated)))
                                    .text_xs()
                                    .text_color(rgb(p.text_muted))
                                    .child("复制")
                                    .on_click(cx.listener(move |ui, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_cmd.clone(),
                                        ));
                                        ui.ai.notice = Some("已复制命令。".into());
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("{key_prefix}-insert")))
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(p.elevated)))
                                    .text_xs()
                                    .text_color(rgb(p.text_muted))
                                    .child("填入")
                                    .on_click(cx.listener(move |ui, _, w, cx| {
                                        ui.insert_ai_command(insert_cmd.clone(), w, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("{key_prefix}-run")))
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .bg(rgb(p.accent))
                                    .hover(|s| s.bg(rgb(p.accent_hover)))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(rgb(0xffffff))
                                    .child(icons::icon("play", 10., 0xffffff))
                                    .child("运行")
                                    .on_click(cx.listener(move |ui, _, _, cx| {
                                        ui.run_ad_hoc_command(run_cmd.clone(), cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .font_family("Consolas")
                    .text_xs()
                    .text_color(rgb(p.text))
                    .child(format!("$ {}", cmd.command)),
            )
            .into_any_element()
    }

    #[inline(never)]
    fn ai_tool_card(&self, card: &ToolCallCard, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::p();
        let card_id = card.id;
        let (status_text, status_fg, status_bg) = match card.status {
            ToolStatus::PendingApproval => ("待确认", p.warn, p.warn_bg),
            ToolStatus::Running => ("执行中…", p.accent_text, p.accent_bg),
            ToolStatus::Done => ("✓ 完成", p.success_text, p.success_bg),
            ToolStatus::Failed => {
                let _ = card.exit_code;
                ("失败", p.danger, p.danger_bg)
            }
            ToolStatus::Rejected => ("已跳过", p.text_dim, p.elevated),
        };
        let status_label: String = match (card.status, card.exit_code) {
            (ToolStatus::Failed, Some(code)) => format!("exit {code}"),
            _ => status_text.to_owned(),
        };
        let chevron = if card.expanded {
            "chevron-down"
        } else {
            "chevron-right"
        };
        let short_cmd = truncate_chars(&card.command, 34);
        let border_col = match card.status {
            ToolStatus::PendingApproval => p.warn,
            ToolStatus::Failed => p.danger,
            _ => p.border_subtle,
        };

        let mut box_div = div()
            .rounded_lg()
            .bg(rgb(p.surface))
            .border_1()
            .border_color(rgb(border_col))
            .flex()
            .flex_col()
            .child(
                div()
                    .id(SharedString::from(format!("tool-hdr-{card_id}")))
                    .px_2p5()
                    .py_2()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(p.elevated)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .min_w_0()
                            .flex_1()
                            .child(icons::icon(chevron, 12., p.text_dim))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_xs()
                                    .text_color(rgb(p.text))
                                    .child(format!("$ {short_cmd}")),
                            ),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(rgba(status_bg))
                            .text_xs()
                            .text_color(rgb(status_fg))
                            .child(status_label),
                    )
                    .on_click(cx.listener(move |ui, _, _, cx| {
                        ui.toggle_tool_expand(card_id, cx);
                    })),
            );

        if card.status == ToolStatus::PendingApproval {
            let (risk_fg, risk_bg) = card.risk.colors();
            let insert_cmd = card.command.clone();
            box_div = box_div.child(
                div()
                    .px_2p5()
                    .pb_2p5()
                    .pt_1()
                    .border_t_1()
                    .border_color(rgb(p.border_subtle))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(theme::pill(card.risk.label(), risk_fg, risk_bg))
                            .child(div().text_xs().text_color(rgb(p.text_muted)).child(
                                if card.reason.is_empty() {
                                    card.risk_note.to_owned()
                                } else {
                                    card.reason.clone()
                                },
                            )),
                    )
                    .child(
                        div()
                            .p_2()
                            .rounded_md()
                            .bg(rgb(p.input_bg))
                            .font_family("Consolas")
                            .text_xs()
                            .text_color(rgb(p.text))
                            .child(card.command.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_1p5()
                            .child(
                                div()
                                    .id(SharedString::from(format!("tool-skip-{card_id}")))
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(p.border))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(p.elevated)))
                                    .text_xs()
                                    .text_color(rgb(p.text_muted))
                                    .child("跳过")
                                    .on_click(cx.listener(move |ui, _, _, cx| {
                                        ui.reject_ai_tool(card_id, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("tool-fill-{card_id}")))
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(p.border))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(p.elevated)))
                                    .text_xs()
                                    .text_color(rgb(p.text_muted))
                                    .child("填入终端")
                                    .on_click(cx.listener(move |ui, _, w, cx| {
                                        ui.insert_ai_command(insert_cmd.clone(), w, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("tool-approve-{card_id}")))
                                    .px_2p5()
                                    .py_1()
                                    .rounded_md()
                                    .bg(rgb(p.accent))
                                    .hover(|s| s.bg(rgb(p.accent_hover)))
                                    .cursor_pointer()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0xffffff))
                                    .child("批准执行")
                                    .on_click(cx.listener(move |ui, _, _, cx| {
                                        ui.approve_ai_tool(card_id, cx);
                                    })),
                            ),
                    ),
            );
        } else if card.expanded {
            let raw_out = card.combined_output();
            let display_out = if raw_out.is_empty() {
                if card.status == ToolStatus::Running {
                    "正在等待目标主机返回输出…".to_owned()
                } else {
                    "(无标准输出)".to_owned()
                }
            } else {
                truncate_bytes(&raw_out, TOOL_OUTPUT_UI_LIMIT)
            };
            let copy_out = raw_out;
            let insert_cmd = card.command.clone();
            box_div = box_div.child(
                div()
                    .px_2p5()
                    .pb_2p5()
                    .pt_1p5()
                    .border_t_1()
                    .border_color(rgb(p.border_subtle))
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .when(!card.reason.is_empty(), |col| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(rgb(p.text_dim))
                                .child(card.reason.clone()),
                        )
                    })
                    .child(
                        div()
                            .p_2()
                            .rounded_md()
                            .bg(rgb(p.input_bg))
                            .font_family("Consolas")
                            .text_xs()
                            .text_color(rgb(p.text_muted))
                            .child(format!("$ {}", card.command)),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("tool-out-{card_id}")))
                            .max_h(px(220.))
                            .overflow_y_scroll()
                            .p_2()
                            .rounded_md()
                            .bg(rgb(p.canvas))
                            .font_family("Consolas")
                            .text_xs()
                            .text_color(rgb(p.text))
                            .child(display_out),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                div()
                                    .id(SharedString::from(format!("tool-copy-out-{card_id}")))
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(p.elevated)))
                                    .text_xs()
                                    .text_color(rgb(p.text_muted))
                                    .child("复制输出")
                                    .on_click(cx.listener(move |ui, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_out.clone(),
                                        ));
                                        ui.ai.notice = Some("已复制命令输出。".into());
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("tool-insert-cmd-{card_id}")))
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(p.elevated)))
                                    .text_xs()
                                    .text_color(rgb(p.text_muted))
                                    .child("填入终端")
                                    .on_click(cx.listener(move |ui, _, w, cx| {
                                        ui.insert_ai_command(insert_cmd.clone(), w, cx);
                                    })),
                            ),
                    ),
            );
        }

        box_div.into_any_element()
    }

    #[inline(never)]
    fn ai_messages_list(&self, target_label: &str, cx: &mut Context<Self>) -> AnyElement {
        if self.ai.items.is_empty() {
            return self.ai_empty_welcome(target_label, cx);
        }
        let p = theme::p();
        let mut list = div()
            .id("ai-messages-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_3()
            .py_3()
            .flex()
            .flex_col()
            .gap_2p5();

        for (idx, item) in self.ai.items.iter().enumerate() {
            match item {
                AgentItem::User(text) => {
                    list = list.child(
                        div().w_full().flex().justify_end().child(
                            div()
                                .max_w(px(WIDTH - 56.))
                                .px_3()
                                .py_2()
                                .rounded_xl()
                                .bg(rgb(p.selected))
                                .border_1()
                                .border_color(rgba(p.accent_border))
                                .text_xs()
                                .text_color(rgb(p.text))
                                .child(text.clone()),
                        ),
                    );
                }
                AgentItem::Assistant { text, commands } => {
                    let mut block = div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(self.ai_prose_block(text));
                    for (cidx, cmd) in commands.iter().enumerate() {
                        block =
                            block.child(self.ai_command_card(format!("cmd-{idx}-{cidx}"), cmd, cx));
                    }
                    list = list.child(block);
                }
                AgentItem::Tool(card) => {
                    list = list.child(self.ai_tool_card(card, cx));
                }
            }
        }

        if self.ai.thinking {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(p.text_muted))
                    .child(theme::dot(p.accent))
                    .child("Agent 正在分析输出并规划下一步…"),
            );
        }

        list.into_any_element()
    }

    #[inline(never)]
    fn ai_composer(
        &self,
        target_label: &str,
        ctx_lines: usize,
        online_ready: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = theme::p();
        let attach = self.ai.config.attach_context;
        let model_label = if online_ready {
            truncate_chars(&self.ai.config.model, 18)
        } else {
            "本地巡检".to_owned()
        };
        let mode = self.ai.config.mode;
        let mode_color = match mode {
            ExecMode::Auto => p.accent_text,
            ExecMode::Ask => p.warn,
            ExecMode::Manual => p.text_muted,
        };

        div()
            .p_3()
            .flex_shrink_0()
            .child(
                div()
                    .p_2()
                    .rounded_xl()
                    .bg(rgb(p.surface))
                    .border_1()
                    .border_color(rgb(p.border))
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div().flex().items_center().justify_between().child(
                            div()
                                .id("ai-context-chip")
                                .px_2()
                                .py_0p5()
                                .rounded_md()
                                .bg(if attach {
                                    rgba(p.accent_bg)
                                } else {
                                    rgb(p.elevated).into()
                                })
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_xs()
                                .text_color(rgb(if attach { p.accent_text } else { p.text_dim }))
                                .child(if attach && ctx_lines > 0 {
                                    format!("@ {target_label} · {ctx_lines}行")
                                } else if attach {
                                    format!("@ {target_label}")
                                } else {
                                    format!("@ {target_label}（不含屏显）")
                                })
                                .on_click(cx.listener(|ui, _, _, cx| {
                                    ui.ai.config.attach_context = !ui.ai.config.attach_context;
                                    let _ = save_config_file(&ui.ai.config);
                                    cx.notify();
                                })),
                        ),
                    )
                    .child(Input::new(&self.ai.prompt))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pt_0p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .id("ai-model-chip")
                                            .px_2()
                                            .py_1()
                                            .rounded_md()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(rgb(p.elevated)))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_xs()
                                            .text_color(rgb(p.text_muted))
                                            .child(theme::dot(if online_ready {
                                                p.success
                                            } else {
                                                p.info
                                            }))
                                            .child(model_label)
                                            .child(icons::icon("chevron-down", 10., p.text_dim))
                                            .on_click(cx.listener(|ui, _, _, cx| {
                                                ui.ai.settings_open = !ui.ai.settings_open;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id("ai-mode-chip")
                                            .px_2()
                                            .py_1()
                                            .rounded_md()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(rgb(p.elevated)))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_xs()
                                            .text_color(rgb(mode_color))
                                            .child(icons::icon("bolt", 11., mode_color))
                                            .child(mode.label())
                                            .child(icons::icon("chevron-down", 10., p.text_dim))
                                            .on_click(cx.listener(|ui, _, _, cx| {
                                                ui.cycle_ai_mode(cx);
                                            })),
                                    ),
                            )
                            .child(if self.ai.busy {
                                div()
                                    .id("ai-stop-btn")
                                    .w(px(28.))
                                    .h(px(28.))
                                    .rounded_full()
                                    .bg(rgb(p.danger))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icons::icon("square", 11., 0xffffff))
                                    .on_click(cx.listener(|ui, _, _, cx| ui.stop_ai_run(cx)))
                            } else {
                                div()
                                    .id("ai-send-btn")
                                    .w(px(28.))
                                    .h(px(28.))
                                    .rounded_full()
                                    .bg(rgb(p.accent))
                                    .hover(|s| s.bg(rgb(p.accent_hover)))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icons::icon("arrow-up", 14., 0xffffff))
                                    .on_click(cx.listener(|ui, _, w, cx| {
                                        ui.send_ai_prompt(None, cx);
                                        ui.ai.prompt.update(cx, |s, cx| s.set_value("", w, cx));
                                    }))
                            }),
                    ),
            )
            .into_any_element()
    }

    #[inline(never)]
    pub fn ai_drawer(&self, cx: &mut Context<Self>) -> Div {
        let p = theme::p();
        let ctx_lines = match &self.page {
            Page::Terminal(frame) if self.ai.config.attach_context => {
                build_sanitized_context(frame).1
            }
            _ => 0,
        };
        let target_label = self
            .active_session_info()
            .map(|(_, label, _)| label)
            .unwrap_or_else(|| "未连接会话".into());
        let online_ready = self.ai.online_ready();

        div()
            .w(px(WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(rgb(p.sidebar))
            .border_l_1()
            .border_color(rgb(p.border_subtle))
            .flex()
            .flex_col()
            .child(self.ai_header(online_ready, cx))
            .when(self.ai.settings_open, |col| {
                col.child(self.ai_settings_card(cx))
            })
            .child(self.ai_messages_list(&target_label, cx))
            .when_some(self.ai.error.clone(), |col, err| {
                col.child(
                    div()
                        .mx_3()
                        .mb_1()
                        .px_3()
                        .py_1p5()
                        .rounded_lg()
                        .bg(rgba(p.danger_bg))
                        .border_1()
                        .border_color(rgba(p.danger_border))
                        .text_xs()
                        .text_color(rgb(p.danger))
                        .child(err),
                )
            })
            .when_some(self.ai.notice.clone(), |col, note| {
                col.child(
                    div()
                        .mx_3()
                        .mb_1()
                        .px_3()
                        .py_1p5()
                        .rounded_lg()
                        .bg(rgba(p.info_bg))
                        .text_xs()
                        .text_color(rgb(p.info))
                        .child(note),
                )
            })
            .child(self.ai_composer(&target_label, ctx_lines, online_ready, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ExecMode, RiskLevel, build_local_ops_plan, extract_commands, parse_endpoint,
        parse_llm_turn, redact_sensitive,
    };

    #[test]
    fn redacts_private_keys_tokens_and_passwords_before_ai_context() {
        let raw = "\
INFO starting service
-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAABG5vbmU=
-----END OPENSSH PRIVATE KEY-----
Authorization: Bearer secret-jwt-token-123
DB_PASSWORD=supersecret password=hunter2 sk-live-1234567890
ERROR connection refused
";
        let clean = redact_sensitive(raw);
        assert!(!clean.contains("b3BlbnNzaC1rZXktdjE"));
        assert!(!clean.contains("secret-jwt-token-123"));
        assert!(!clean.contains("hunter2"));
        assert!(!clean.contains("sk-live-1234567890"));
        assert!(clean.contains("[REDACTED PRIVATE KEY]"));
        assert!(clean.contains("ERROR connection refused"));
    }

    #[test]
    fn extracts_fenced_commands_and_classifies_risk_levels() {
        let md = "\
先检查端口：
```sh
ss -tulpn | grep 8080
```
重启服务：
```bash
systemctl restart nginx
```
危险操作：
```sh
rm -rf /var/tmp/cache
```
";
        let cmds = extract_commands(md);
        assert_eq!(cmds.len(), 3);
        assert_eq!(cmds[0].risk, RiskLevel::ReadOnly);
        assert_eq!(cmds[1].risk, RiskLevel::Modify);
        assert_eq!(cmds[2].risk, RiskLevel::Destructive);
    }

    #[test]
    fn parses_openai_tool_calls_and_local_ops_plan() {
        let payload = serde_json::json!({
            "choices": [{
                "message": {
                    "content": "先检查监听端口。",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": {
                            "name": "run_command",
                            "arguments": "{\"command\":\"ss -tulpn\",\"reason\":\"列出监听端口\"}"
                        }
                    }]
                }
            }]
        });
        let turn = parse_llm_turn(&payload).unwrap();
        assert_eq!(turn.content, "先检查监听端口。");
        assert_eq!(turn.tool_calls.len(), 1);
        assert_eq!(turn.tool_calls[0].command, "ss -tulpn");

        let (_, steps) = build_local_ops_plan("执行主机健康巡检", "", true);
        assert!(!steps.is_empty());
        assert_eq!(ExecMode::Auto.next(), ExecMode::Ask);
        assert_eq!(ExecMode::Ask.next(), ExecMode::Manual);
        assert_eq!(ExecMode::Manual.next(), ExecMode::Auto);
        assert_eq!(
            parse_endpoint("http://127.0.0.1:11434/v1").unwrap(),
            (
                false,
                "127.0.0.1".into(),
                11434,
                "/v1/chat/completions".into()
            )
        );
    }
}
