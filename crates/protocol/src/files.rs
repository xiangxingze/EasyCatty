use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Copy, Clone, PartialEq, Eq)]
pub enum Side {
    Local,
    Remote,
}

#[derive(Serialize, Deserialize)]
pub struct Browse {
    pub ticket: u64,
    pub side: Side,
    pub path: String,
    pub create: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Folder {
    pub path: String,
    pub entries: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct TextFile {
    pub path: String,
    pub content: String,
    pub mtime: Option<u32>,
}

// Never display arbitrary server messages (they can contain paths or secrets).
#[derive(Serialize, Deserialize, Copy, Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    Invalid,
    Missing,
    Permission,
    Full,
    Disconnected,
    Unavailable,
    Exists,
    TooMany,
    TooLarge,
    Binary,
    Canceled,
    Changed,
    Busy,
    UnsafeReplace,
    Io,
}

impl Problem {
    pub fn message(self) -> &'static str {
        match self {
            Self::Invalid => "路径或名称无效。请使用本机盘符或远程绝对路径。",
            Self::Missing => "找不到文件或目录。",
            Self::Permission => "权限不足。",
            Self::Full => "磁盘空间不足。",
            Self::Disconnected => "连接中断或操作超时。",
            Self::Unavailable => "服务器未提供可用的 SFTP 服务。",
            Self::Exists => "目标已存在。",
            Self::TooMany => "目录过大，未显示不完整的列表。",
            Self::TooLarge => "文件超过 512 KB，请下载后编辑。",
            Self::Binary => "二进制或非 UTF-8 文件不支持内置编辑。",
            Self::Canceled => "已取消。",
            Self::Changed => "源或目标已变化，请重新核对。",
            Self::Busy => "任务进行中或队列已满，请稍后再试。",
            Self::UnsafeReplace => "服务器不支持原子覆盖，原文件未替换。",
            Self::Io => "文件操作失败，请核对路径和文件状态。",
        }
    }
}

pub fn child(side: Side, parent: &str, name: &str) -> String {
    match side {
        #[cfg(windows)]
        Side::Local => format!("{}\\{name}", parent.trim_end_matches(['\\', '/'])),
        #[cfg(unix)]
        Side::Local => format!("{}/{name}", parent.trim_end_matches('/')),
        Side::Remote => format!("{}/{name}", parent.trim_end_matches('/')),
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Plan {
    pub from: Side,
    pub local: String,
    pub remote: String,
    pub name: String,
}

impl Plan {
    pub fn path(&self, side: Side) -> String {
        child(
            side,
            if side == Side::Local {
                &self.local
            } else {
                &self.remote
            },
            &self.name,
        )
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Queued,
    Running,
    Canceling,
    Committing,
    Done,
    Failed(Problem),
}

impl State {
    pub fn active(self) -> bool {
        !matches!(self, Self::Done | Self::Failed(_))
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Transfer {
    pub id: u64,
    pub session: crate::SessionId,
    pub target: crate::Target,
    pub plan: Plan,
    pub total: u64,
    pub bytes: u64,
    pub speed: u64,
    pub state: State,
}
