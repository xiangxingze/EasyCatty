use crate::SessionId;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Local,
    Remote,
    Dynamic,
}

impl Mode {
    pub fn flag(self) -> &'static str {
        match self {
            Self::Local => "-L",
            Self::Remote => "-R",
            Self::Dynamic => "-D",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "本地转发 (-L)",
            Self::Remote => "远程转发 (-R)",
            Self::Dynamic => "SOCKS5 (-D)",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
            Self::Dynamic => "dynamic",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "local" => Some(Self::Local),
            "remote" => Some(Self::Remote),
            "dynamic" => Some(Self::Dynamic),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub mode: Mode,
    pub bind_host: String,
    pub bind_port: u16,
    pub target_host: String,
    pub target_port: u16,
}

impl Rule {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.bind_host.trim().is_empty()
            || self.bind_host.len() > 255
            || self
                .bind_host
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err("请填写有效的监听地址（例如 127.0.0.1）。");
        }
        if self.bind_port == 0 {
            return Err("监听端口必须在 1 到 65535 之间。");
        }
        if self.mode != Mode::Dynamic {
            if self.target_host.trim().is_empty()
                || self.target_host.len() > 255
                || self
                    .target_host
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control())
            {
                return Err("请填写有效的目标主机地址。");
            }
            if self.target_port == 0 {
                return Err("目标端口必须在 1 到 65535 之间。");
            }
        }
        Ok(())
    }

    pub fn summary(&self) -> String {
        match self.mode {
            Mode::Dynamic => format!("{}:{} (SOCKS5)", self.bind_host, self.bind_port),
            Mode::Local => format!(
                "{}:{} → {}:{}",
                self.bind_host, self.bind_port, self.target_host, self.target_port
            ),
            Mode::Remote => format!(
                "远端 {}:{} → 本机 {}:{}",
                self.bind_host, self.bind_port, self.target_host, self.target_port
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tunnel {
    pub id: u64,
    pub session: SessionId,
    pub host_label: String,
    pub rule: Rule,
    pub active_conns: u32,
    pub total_conns: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
}
