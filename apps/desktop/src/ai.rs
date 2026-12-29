use super::*;
use gpui_component::Disableable;
use serde::{Deserialize, Serialize};
use std::{ffi::c_void, path::PathBuf, ptr};

pub const WIDTH: f32 = 408.;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiConfig {
    pub base_url: String,
    pub model: String,
    pub attach_context: bool,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.openai.com/v1".into(),
            model: "gpt-4o-mini".into(),
            attach_context: true,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSuggestion {
    pub command: String,
    pub risk: RiskLevel,
    pub reason: &'static str,
}

#[derive(Clone, Debug)]
pub struct ChatMessage {
    pub user: bool,
    pub text: String,
    pub commands: Vec<CommandSuggestion>,
    pub mode_tag: Option<&'static str>,
}

pub struct AiState {
    pub config: AiConfig,
    pub has_key: bool,
    pub settings_open: bool,
    pub busy: bool,
    pub notice: Option<String>,
    pub error: Option<String>,
    pub messages: Vec<ChatMessage>,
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

impl AiState {
    pub fn new(window: &mut Window, cx: &mut Context<EasyCatty>) -> Self {
        let config = load_config();
        let has_key = key_path().is_some_and(|p| p.exists());
        let prompt = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("询问 EasyCatty 副驾 — 按 Enter 发送，命令仅填入不自动执行")
        });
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
                .placeholder("gpt-4o-mini / deepseek-chat / qwen2.5")
        });
        let api_key = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("留空则保留已保存的 DPAPI 密钥（本地 Ollama 可不填）")
        });
        Self {
            config,
            has_key,
            settings_open: false,
            busy: false,
            notice: None,
            error: None,
            messages: Vec::new(),
            prompt,
            base_url,
            model,
            api_key,
        }
    }
}

/// Strips private keys, bearer tokens, API keys, and inline password/secret assignments.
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
        "| sh",
        "| bash",
        "| iex",
    ];
    if destructive.iter().any(|p| low.contains(p)) {
        return (
            RiskLevel::Destructive,
            "包含删除/重启/管道执行等高危操作，请逐字核对",
        );
    }
    let modify = [
        "systemctl restart",
        "systemctl stop",
        "systemctl disable",
        "kill ",
        "pkill ",
        "apt ",
        "yum ",
        "dnf ",
        "chmod ",
        "chown ",
        "mv ",
        "rm ",
        "sed -i",
        "tee ",
        "docker stop",
        "docker rm",
        "kubectl apply",
        "kubectl delete",
    ];
    if modify.iter().any(|p| low.contains(p)) {
        return (RiskLevel::Modify, "会变更系统或服务状态，确认后再回车执行");
    }
    (RiskLevel::ReadOnly, "只读检查命令，仍需人工确认执行")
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
                in_block = false;
                if is_shell {
                    let cmd = buf.join("\n").trim().to_owned();
                    if !cmd.is_empty() && cmd.len() <= 2048 {
                        let (risk, reason) = classify_risk(&cmd);
                        out.push(CommandSuggestion {
                            command: cmd,
                            risk,
                            reason,
                        });
                    }
                }
            }
        } else if in_block && is_shell {
            buf.push(line);
        }
    }
    out
}

/// Deterministic zero-key local ops diagnosis so the copilot is useful even before configuring an LLM API key.
pub fn local_diagnose(prompt: &str, context: &str, is_windows_local: bool) -> ChatMessage {
    let combined = format!("{prompt}\n{context}").to_ascii_lowercase();
    let mut notes = Vec::new();
    let mut cmds: Vec<&'static str> = Vec::new();

    if combined.contains("address already in use")
        || combined.contains("eaddrinuse")
        || combined.contains("端口")
    {
        notes.push("检测到端口占用排查场景：先定位占用该端口的 PID 与进程路径，不要盲目 kill。");
        if is_windows_local {
            cmds.push("Get-NetTCPConnection -State Listen | Select-Object LocalAddress,LocalPort,OwningProcess | Sort-Object LocalPort");
        } else {
            cmds.push("ss -tulpn | head -n 30");
        }
    }
    if combined.contains("no space left")
        || combined.contains("磁盘")
        || combined.contains("disk")
        || combined.contains("内存")
        || combined.contains("oom")
    {
        notes.push("检测到磁盘或内存压力排查：先检查挂载点、inode 及占用最大的前 10 个进程。");
        if is_windows_local {
            cmds.push("Get-PSDrive -PSProvider FileSystem | Select-Object Name,Used,Free");
            cmds.push("Get-Process | Sort-Object WorkingSet64 -Descending | Select-Object -First 10 Name,Id,@{N='MB';E={[math]::Round($_.WorkingSet64/1MB,1)}}");
        } else {
            cmds.push("df -hT && df -ih | head -n 15");
            cmds.push("free -h && ps -eo pid,ppid,cmd,%mem,%cpu --sort=-%mem | head -n 12");
        }
    }
    if combined.contains("permission denied") || combined.contains("denied") {
        notes.push("检测到权限拒绝（Permission denied）：核对当前用户 UID/组、目标文件权限及 SELinux/ACL。");
        if !is_windows_local {
            cmds.push("id && ls -la");
        } else {
            cmds.push("whoami /groups");
        }
    }
    if combined.contains("connection refused")
        || combined.contains("timeout")
        || combined.contains("failed")
        || combined.contains("error")
        || combined.contains("fatal")
        || combined.contains("报错")
        || combined.contains("服务")
    {
        notes.push("检测到服务异常或连接超时信号：优先查看服务运行状态与最近 50 行错误日志。");
        if is_windows_local {
            cmds.push("Get-Service | Where-Object {$_.Status -eq 'Running'} | Select-Object -First 15 Name,DisplayName,Status");
        } else {
            cmds.push("systemctl --failed --no-pager && journalctl -p err -n 30 --no-pager");
        }
    }
    if notes.is_empty() {
        notes.push("当前未配置在线大模型 API Key，已使用内置离线诊断模式提供只读排障建议。点击右上角「配置」即可接入 OpenAI / DeepSeek / 本地 Ollama 等兼容接口。");
        if is_windows_local {
            cmds.push(
                "Get-Process | Sort-Object CPU -Descending | Select-Object -First 8 Name,Id,CPU",
            );
        } else {
            cmds.push("uname -a && uptime && free -h && df -h /");
        }
    }

    let commands = cmds
        .into_iter()
        .map(|c| {
            let (risk, reason) = classify_risk(c);
            CommandSuggestion {
                command: c.to_owned(),
                risk,
                reason,
            }
        })
        .collect();
    ChatMessage {
        user: false,
        text: notes.join("\n"),
        commands,
        mode_tag: Some("离线诊断"),
    }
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

fn call_openai_compat(
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    user_prompt: &str,
    context: Option<&str>,
) -> Result<String, String> {
    let (secure, host, port, path) = parse_endpoint(base_url)?;
    let system_prompt = "你是 EasyCatty 的受控 AI 运维副驾。用简洁中文解释根因并给出建议命令；每条建议命令必须放进独立的 ```sh 或 ```powershell 代码块；优先给只读诊断命令，严禁假设你已执行任何命令。";
    let user_content = match context {
        Some(ctx) if !ctx.trim().is_empty() => {
            format!(
                "用户问题：{user_prompt}\n\n已授权附带的当前终端可见屏幕（已脱敏）：\n```\n{ctx}\n```"
            )
        }
        _ => user_prompt.to_owned(),
    };
    let payload = serde_json::json!({
        "model": model,
        "temperature": 0.2,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_content }
        ]
    });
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
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 20_000, 45_000);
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
        let text = val
            .pointer("/choices/0/message/content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "模型响应中缺少 choices[0].message.content 字段。".to_owned())?;
        Ok(text.to_owned())
    }
}

impl EasyCatty {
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
        self.ai.notice = Some("模型配置已保存（API Key 仅由本机 DPAPI 加密保管）。".into());
        self.ai.settings_open = false;
        cx.notify();
    }

    pub fn send_ai_prompt(&mut self, preset: Option<&'static str>, cx: &mut Context<Self>) {
        if self.ai.busy {
            return;
        }
        let text = match preset {
            Some(p) => p.to_owned(),
            None => self.ai.prompt.read(cx).value().trim().to_owned(),
        };
        if text.is_empty() {
            return;
        }
        let context = if self.ai.config.attach_context
            && let Page::Terminal(frame) = &self.page
        {
            let (ctx, _) = build_sanitized_context(frame);
            Some(ctx)
        } else {
            None
        };
        let is_windows_local = self.current().is_some_and(|t| t.local);
        self.ai.messages.push(ChatMessage {
            user: true,
            text: text.clone(),
            commands: Vec::new(),
            mode_tag: None,
        });
        self.ai.error = None;
        self.ai.notice = None;

        let is_local_endpoint = self.ai.config.base_url.starts_with("http://127.0.0.1")
            || self.ai.config.base_url.starts_with("http://localhost");
        let key = load_api_key();
        if key.is_none() && !is_local_endpoint {
            let reply = local_diagnose(&text, context.as_deref().unwrap_or(""), is_windows_local);
            self.ai.messages.push(reply);
            cx.notify();
            return;
        }

        let base_url = self.ai.config.base_url.clone();
        let model = self.ai.config.model.clone();
        self.ai.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    call_openai_compat(&base_url, &model, key.as_deref(), &text, context.as_deref())
                })
                .await;
            let _ = this.update(cx, |ui, cx| {
                ui.ai.busy = false;
                match res {
                    Ok(markdown) => {
                        let commands = extract_commands(&markdown);
                        ui.ai.messages.push(ChatMessage {
                            user: false,
                            text: markdown,
                            commands,
                            mode_tag: Some("在线模型"),
                        });
                    }
                    Err(err) => {
                        ui.ai.error = Some(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Inserts a reviewed command into the active terminal WITHOUT pressing Enter.
    pub fn insert_ai_command(
        &mut self,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.live_id() else {
            self.ai.error = Some("当前会话已离线，无法填入命令。".into());
            cx.notify();
            return;
        };
        let clean = command.trim_end_matches(['\r', '\n']).to_owned();
        if clean.is_empty() {
            return;
        }
        if clean.contains(['\r', '\n', '\t']) {
            self.paste_text(clean, cx);
        } else if self
            .requests
            .try_send(Request::Key(id, protocol::Input::Text(clean)))
            .is_ok()
        {
            self.ai.notice =
                Some("已填入终端输入行（未自动回车，请人工核对后按 Enter 执行）。".into());
            self.focus.focus(window);
        } else {
            self.ai.error = Some("命令未能填入，请重试。".into());
        }
        cx.notify();
    }

    #[inline(never)]
    fn ai_header(&self, online_ready: bool, cx: &mut Context<Self>) -> AnyElement {
        let dot_col = if online_ready {
            theme::p().success
        } else {
            theme::p().info
        };
        div()
            .h(px(40.))
            .px_3()
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(theme::p().border_subtle))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(icons::icon("sparkles", 14., theme::p().accent_text))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::p().text))
                            .child("EasyCatty 副驾"),
                    )
                    .child(theme::dot(dot_col)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id("ai-clear")
                            .w(px(26.))
                            .h(px(26.))
                            .rounded_md()
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(rgb(theme::p().elevated)))
                            .child(icons::icon("plus", 13., theme::p().text_muted))
                            .on_click(cx.listener(|ui, _, _, cx| {
                                ui.ai.messages.clear();
                                ui.ai.error = None;
                                ui.ai.notice = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("ai-settings-toggle")
                            .w(px(26.))
                            .h(px(26.))
                            .rounded_md()
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(self.ai.settings_open, |d| d.bg(rgba(theme::p().accent_bg)))
                            .hover(|s| s.bg(rgb(theme::p().elevated)))
                            .child(icons::icon(
                                "settings",
                                13.,
                                if self.ai.settings_open {
                                    theme::p().accent_text
                                } else {
                                    theme::p().text_muted
                                },
                            ))
                            .on_click(cx.listener(|ui, _, _, cx| {
                                ui.ai.settings_open = !ui.ai.settings_open;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("ai-close")
                            .w(px(26.))
                            .h(px(26.))
                            .rounded_md()
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(rgb(theme::p().elevated)))
                            .child(icons::icon("win-close", 12., theme::p().text_muted))
                            .on_click(cx.listener(|ui, _, w, cx| ui.toggle_ai(w, cx))),
                    ),
            )
            .into_any_element()
    }

    #[inline(never)]
    fn ai_settings_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let preset_btn = |id: &'static str,
                          label: &'static str,
                          url: &'static str,
                          model: &'static str,
                          cx: &mut Context<Self>| {
            div()
                .id(id)
                .px_2()
                .py(px(3.))
                .rounded_md()
                .bg(rgb(theme::p().elevated))
                .border_1()
                .border_color(rgb(theme::p().border_subtle))
                .cursor_pointer()
                .text_xs()
                .text_color(rgb(theme::p().text_muted))
                .hover(|s| {
                    s.border_color(rgba(theme::p().accent_border))
                        .text_color(rgb(theme::p().text))
                })
                .child(label)
                .on_click(cx.listener(move |ui, _, w, cx| {
                    ui.ai.base_url.update(cx, |s, cx| s.set_value(url, w, cx));
                    ui.ai.model.update(cx, |s, cx| s.set_value(model, w, cx));
                    cx.notify();
                }))
        };
        div()
            .px_4()
            .py_3()
            .flex_shrink_0()
            .bg(rgb(theme::p().surface))
            .border_b_1()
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
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::p().text))
                            .child("模型与接口（BYOK）"),
                    )
                    .when(self.ai.has_key, |r| {
                        r.child(theme::pill(
                            "DPAPI 已加密",
                            theme::p().success_text,
                            theme::p().success_bg,
                        ))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(preset_btn(
                        "ai-preset-deepseek",
                        "DeepSeek",
                        "https://api.deepseek.com/v1",
                        "deepseek-chat",
                        cx,
                    ))
                    .child(preset_btn(
                        "ai-preset-openai",
                        "OpenAI",
                        "https://api.openai.com/v1",
                        "gpt-4o-mini",
                        cx,
                    ))
                    .child(preset_btn(
                        "ai-preset-ollama",
                        "Ollama 本地",
                        "http://127.0.0.1:11434/v1",
                        "qwen2.5:7b",
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::p().text_dim))
                            .child("接口地址"),
                    )
                    .child(Input::new(&self.ai.base_url).xsmall()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::p().text_dim))
                            .child("模型名称"),
                    )
                    .child(Input::new(&self.ai.model).xsmall()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::p().text_dim))
                            .child("API Key（独立 DPAPI 加密，不入明文配置）"),
                    )
                    .child(Input::new(&self.ai.api_key).xsmall().mask_toggle()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt_1()
                    .child(
                        Button::new("ai-key-clear")
                            .xsmall()
                            .ghost()
                            .disabled(!self.ai.has_key)
                            .label("清除密钥")
                            .on_click(cx.listener(|ui, _, _, cx| {
                                clear_api_key();
                                ui.ai.has_key = false;
                                ui.ai.notice = Some("已清除 DPAPI 加密密钥。".into());
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("ai-save-cfg")
                            .xsmall()
                            .primary()
                            .label("保存配置")
                            .on_click(cx.listener(|ui, _, w, cx| {
                                ui.save_ai_settings(w, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    #[inline(never)]
    fn ai_empty_welcome(&self, cx: &mut Context<Self>) -> AnyElement {
        let card = |id: &'static str,
                    icon: &'static str,
                    title: &'static str,
                    sub: &'static str,
                    prompt: &'static str,
                    cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .p_3()
                .rounded_lg()
                .bg(rgb(theme::p().surface))
                .border_1()
                .border_color(rgb(theme::p().border_subtle))
                .cursor_pointer()
                .hover(|s| {
                    s.bg(rgb(theme::p().elevated))
                        .border_color(rgba(theme::p().accent_border))
                })
                .flex()
                .flex_col()
                .gap_1()
                .on_click(cx.listener(move |ui, _, _, cx| {
                    ui.send_ai_prompt(Some(prompt), cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(icons::icon(icon, 13., theme::p().accent_text))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(theme::p().text))
                                .child(title),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::p().text_dim))
                        .child(sub),
                )
        };
        div()
            .flex_1()
            .flex()
            .flex_col()
            .justify_center()
            .gap_4()
            .py_6()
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
                            .bg(rgba(theme::p().accent_bg))
                            .border_1()
                            .border_color(rgba(theme::p().accent_border))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icons::icon("sparkles", 20., theme::p().accent_text)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::p().text))
                            .child("有什么可以帮你排查的？"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::p().text_dim))
                            .child("自动脱敏终端上下文 · 命令仅填入不自动执行"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(card(
                                "ai-q-err",
                                "bolt",
                                "分析当前报错",
                                "读取屏幕异常并给排查建议",
                                "分析当前终端报错并给出只读排查命令",
                                cx,
                            ))
                            .child(card(
                                "ai-q-port",
                                "terminal",
                                "排查端口占用",
                                "定位监听端口与进程 PID",
                                "排查当前监听端口与进程占用",
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(card(
                                "ai-q-res",
                                "server",
                                "磁盘与内存",
                                "检查空间、inode 与高耗进程",
                                "检查磁盘空间与高内存占用进程",
                                cx,
                            ))
                            .child(card(
                                "ai-q-svc",
                                "shield",
                                "服务与日志",
                                "查看异常服务与最近错误日志",
                                "排查异常服务与最近错误日志",
                                cx,
                            )),
                    ),
            )
            .into_any_element()
    }

    #[inline(never)]
    fn ai_command_card(
        &self,
        mi: usize,
        ci: usize,
        suggestion: &CommandSuggestion,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (rfg, _) = suggestion.risk.colors();
        let cmd_for_insert = suggestion.command.clone();
        let cmd_for_copy = suggestion.command.clone();
        div()
            .rounded_lg()
            .bg(rgb(theme::p().input_bg))
            .border_1()
            .border_color(rgb(theme::p().border_subtle))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_2p5()
                    .py(px(5.))
                    .bg(rgb(theme::p().surface))
                    .border_b_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .flex_1()
                            .min_w_0()
                            .child(theme::dot(rfg))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(rfg))
                                    .child(suggestion.risk.label()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(rgb(theme::p().text_dim))
                                    .child(suggestion.reason),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_shrink_0()
                            .child(
                                div()
                                    .id(("ai-copy", mi * 64 + ci))
                                    .px_1p5()
                                    .py(px(2.))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(rgb(theme::p().text_muted))
                                    .hover(|s| {
                                        s.bg(rgb(theme::p().elevated))
                                            .text_color(rgb(theme::p().text))
                                    })
                                    .child(icons::icon("copy", 11., theme::p().text_muted))
                                    .child("复制")
                                    .on_click(cx.listener(move |ui, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            cmd_for_copy.clone(),
                                        ));
                                        ui.ai.notice = Some("命令已复制到剪贴板。".into());
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id(("ai-insert", mi * 64 + ci))
                                    .px_2()
                                    .py(px(2.))
                                    .rounded_sm()
                                    .bg(rgba(theme::p().accent_bg))
                                    .border_1()
                                    .border_color(rgba(theme::p().accent_border))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(theme::p().accent_text))
                                    .hover(|s| {
                                        s.bg(rgb(theme::p().accent)).text_color(rgb(0xffffff))
                                    })
                                    .child(icons::icon(
                                        "corner-down-left",
                                        11.,
                                        theme::p().accent_text,
                                    ))
                                    .child("填入终端")
                                    .on_click(cx.listener(move |ui, _, w, cx| {
                                        ui.insert_ai_command(cmd_for_insert.clone(), w, cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .px_3()
                    .py_2()
                    .flex()
                    .items_start()
                    .gap_1p5()
                    .font_family("Consolas")
                    .text_xs()
                    .child(div().text_color(rgb(theme::p().text_dim)).child("$"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(rgb(theme::p().text))
                            .child(suggestion.command.clone()),
                    ),
            )
            .into_any_element()
    }

    #[inline(never)]
    fn ai_prose_block(&self, text: &str) -> AnyElement {
        let mut col = div().flex().flex_col().gap_1p5();
        let mut in_fence = false;
        for raw in text.lines() {
            let line = raw.trim();
            if line.starts_with("```") {
                in_fence = !in_fence;
                continue;
            }
            if in_fence || line.is_empty() {
                continue;
            }
            if let Some(heading) = line
                .strip_prefix("### ")
                .or_else(|| line.strip_prefix("## "))
                .or_else(|| line.strip_prefix("# "))
            {
                col = col.child(
                    div()
                        .pt_1()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::p().text))
                        .child(heading.to_owned()),
                );
            } else if let Some(item) = line
                .strip_prefix("- ")
                .or_else(|| line.strip_prefix("* "))
                .or_else(|| line.strip_prefix("• "))
            {
                col = col.child(
                    div()
                        .flex()
                        .items_start()
                        .gap_1p5()
                        .text_xs()
                        .text_color(rgb(theme::p().text_muted))
                        .child(div().text_color(rgb(theme::p().accent_text)).child("•"))
                        .child(div().flex_1().min_w_0().child(item.to_owned())),
                );
            } else {
                col = col.child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::p().text))
                        .child(line.to_owned()),
                );
            }
        }
        col.into_any_element()
    }

    #[inline(never)]
    fn ai_messages_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut list = div()
            .id("ai-messages")
            .flex_1()
            .min_h_0()
            .px_4()
            .py_3()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_4();

        if self.ai.messages.is_empty() {
            return list.child(self.ai_empty_welcome(cx)).into_any_element();
        }

        for (mi, msg) in self.ai.messages.iter().enumerate() {
            if msg.user {
                list = list.child(
                    div().flex().justify_end().child(
                        div()
                            .max_w(px(320.))
                            .px_3()
                            .py_2()
                            .rounded_xl()
                            .bg(rgb(theme::p().surface))
                            .border_1()
                            .border_color(rgb(theme::p().border_subtle))
                            .text_xs()
                            .text_color(rgb(theme::p().text))
                            .child(msg.text.clone()),
                    ),
                );
            } else {
                let mut turn = div()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(icons::icon("sparkles", 12., theme::p().accent_text))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(theme::p().text_muted))
                                    .child("EasyCatty 副驾"),
                            )
                            .when_some(msg.mode_tag, |row, tag| {
                                row.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(theme::p().text_dim))
                                        .child(format!("· {tag}")),
                                )
                            }),
                    )
                    .child(self.ai_prose_block(&msg.text));
                for (ci, suggestion) in msg.commands.iter().enumerate() {
                    turn = turn.child(self.ai_command_card(mi, ci, suggestion, cx));
                }
                list = list.child(turn);
            }
        }
        list.into_any_element()
    }

    #[inline(never)]
    fn ai_composer(
        &self,
        ctx_lines: usize,
        online_ready: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let model_label = if online_ready {
            if self.ai.config.model.is_empty() {
                "在线模型".to_owned()
            } else {
                self.ai.config.model.clone()
            }
        } else {
            "离线诊断".to_owned()
        };
        let send_bg = if self.ai.busy {
            theme::p().elevated
        } else {
            theme::p().accent
        };
        div()
            .px_3()
            .pb_3()
            .pt_1()
            .flex_shrink_0()
            .child(
                div()
                    .rounded_xl()
                    .bg(rgb(theme::p().surface))
                    .border_1()
                    .border_color(rgb(theme::p().border))
                    .px_3()
                    .pt_2p5()
                    .pb_2()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div().min_h(px(34.)).flex().items_center().child(
                            Input::new(&self.ai.prompt)
                                .appearance(false)
                                .bordered(false)
                                .focus_bordered(false),
                        ),
                    )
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
                                    .gap_1p5()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .id("ai-ctx-toggle")
                                            .px_2()
                                            .py(px(3.))
                                            .rounded_md()
                                            .cursor_pointer()
                                            .bg(if self.ai.config.attach_context {
                                                rgba(theme::p().accent_bg)
                                            } else {
                                                rgb(theme::p().elevated)
                                            })
                                            .border_1()
                                            .border_color(if self.ai.config.attach_context {
                                                rgba(theme::p().accent_border)
                                            } else {
                                                rgb(theme::p().border_subtle)
                                            })
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_xs()
                                            .text_color(rgb(if self.ai.config.attach_context {
                                                theme::p().accent_text
                                            } else {
                                                theme::p().text_dim
                                            }))
                                            .on_click(cx.listener(|ui, _, _, cx| {
                                                ui.ai.config.attach_context =
                                                    !ui.ai.config.attach_context;
                                                let _ = save_config_file(&ui.ai.config);
                                                cx.notify();
                                            }))
                                            .child(if self.ai.config.attach_context {
                                                format!("@ 屏幕 {ctx_lines}行")
                                            } else {
                                                "@ 屏幕 关".into()
                                            }),
                                    )
                                    .child(
                                        div()
                                            .id("ai-model-chip")
                                            .px_2()
                                            .py(px(3.))
                                            .rounded_md()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(rgb(theme::p().elevated)))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_xs()
                                            .text_color(rgb(theme::p().text_muted))
                                            .on_click(cx.listener(|ui, _, _, cx| {
                                                ui.ai.settings_open = !ui.ai.settings_open;
                                                cx.notify();
                                            }))
                                            .child(theme::dot(if online_ready {
                                                theme::p().success
                                            } else {
                                                theme::p().info
                                            }))
                                            .child(model_label)
                                            .child(icons::icon(
                                                "chevron-down",
                                                11.,
                                                theme::p().text_dim,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_xs()
                                            .text_color(rgb(theme::p().text_dim))
                                            .child(icons::icon(
                                                "shield",
                                                11.,
                                                theme::p().success_text,
                                            ))
                                            .child("只填不执行"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("ai-send")
                                    .w(px(28.))
                                    .h(px(28.))
                                    .rounded_full()
                                    .flex_shrink_0()
                                    .bg(rgb(send_bg))
                                    .when(!self.ai.busy, |d| {
                                        d.cursor_pointer()
                                            .hover(|s| s.bg(rgb(theme::p().accent_hover)))
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icons::icon("arrow-up", 14., 0xffffff))
                                    .on_click(cx.listener(|ui, _, w, cx| {
                                        if ui.ai.busy {
                                            return;
                                        }
                                        ui.send_ai_prompt(None, cx);
                                        ui.ai.prompt.update(cx, |s, cx| s.set_value("", w, cx));
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    #[inline(never)]
    pub fn ai_drawer(&self, cx: &mut Context<Self>) -> Div {
        let ctx_lines = match &self.page {
            Page::Terminal(frame) if self.ai.config.attach_context => {
                build_sanitized_context(frame).1
            }
            _ => 0,
        };
        let is_local_ep = self.ai.config.base_url.starts_with("http://127.0.0.1")
            || self.ai.config.base_url.starts_with("http://localhost");
        let online_ready = self.ai.has_key || is_local_ep;

        div()
            .w(px(WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(rgb(theme::p().sidebar))
            .border_l_1()
            .border_color(rgb(theme::p().border_subtle))
            .flex()
            .flex_col()
            .child(self.ai_header(online_ready, cx))
            .when(self.ai.settings_open, |col| {
                col.child(self.ai_settings_card(cx))
            })
            .child(self.ai_messages_list(cx))
            .when_some(self.ai.error.clone(), |col, err| {
                col.child(
                    div()
                        .mx_3()
                        .mb_1()
                        .px_3()
                        .py_1p5()
                        .rounded_lg()
                        .bg(rgba(theme::p().danger_bg))
                        .border_1()
                        .border_color(rgba(theme::p().danger_border))
                        .text_xs()
                        .text_color(rgb(theme::p().danger))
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
                        .bg(rgba(theme::p().info_bg))
                        .text_xs()
                        .text_color(rgb(theme::p().info))
                        .child(note),
                )
            })
            .child(self.ai_composer(ctx_lines, online_ready, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{RiskLevel, extract_commands, local_diagnose, parse_endpoint, redact_sensitive};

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
    fn offline_diagnose_produces_safe_commands_for_common_errors() {
        let msg = local_diagnose(
            "分析当前报错",
            "listen tcp :8080: bind: address already in use",
            false,
        );
        assert!(!msg.commands.is_empty());
        assert!(msg.commands.iter().all(|c| c.risk == RiskLevel::ReadOnly));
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
