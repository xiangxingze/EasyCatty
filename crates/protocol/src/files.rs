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
    pub action: Option<FolderAction>,
}

#[derive(Serialize, Deserialize, Clone)]
pub enum FolderAction {
    NewFolder(String),
    NewFile(String),
    Rename {
        name: String,
        dir: bool,
        new_name: String,
    },
    Permissions {
        items: Vec<FileItem>,
        mode: u32,
        recursive: bool,
    },
    BatchRename {
        items: Vec<FileItem>,
        pattern: String,
    },
    Pack {
        items: Vec<FileItem>,
        name: String,
    },
    Extract {
        archive: String,
        name: String,
    },
    Delete(Vec<FileItem>),
    Paste {
        source: String,
        items: Vec<FileItem>,
        cut: bool,
    },
}

#[derive(Clone, Serialize, Deserialize)]
pub struct FileItem {
    pub name: String,
    pub dir: bool,
}

#[derive(Serialize, Deserialize)]
pub struct Folder {
    pub path: String,
    pub entries: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
pub struct Entry {
    pub modified: Option<i64>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub mode: Option<u32>,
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
    FolderExists,
    IntoSelf,
    BatchStopped,
    UnsupportedEntry,
    Archive,
    ArchiveLimit,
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
            Self::IntoSelf => "请选择其他目标目录，不能粘贴到原目录或自身的子目录。",
            Self::BatchStopped => "操作中断，部分项目可能已处理。请刷新目录后核对。",
            Self::FolderExists => "目标已有同名项目。为防止覆盖，不自动合并文件夹。",
            Self::UnsupportedEntry => "目录包含链接、特殊文件或不兼容的名称，操作已停止。",
            Self::Exists => "目标已存在。",
            Self::TooMany => "项目过多，请缩小范围后再试。",
            Self::TooLarge => "文件超过 512 KB，请下载后编辑。",
            Self::Binary => "二进制或非 UTF-8 文件不支持内置编辑。",
            Self::Canceled => "已取消。",
            Self::Changed => "源或目标已变化，请重新核对。",
            Self::Busy => "任务进行中或队列已满，请稍后再试。",
            Self::UnsafeReplace => "服务器不支持原子覆盖，原文件未替换。",
            Self::Archive => "无效的压缩包或格式不支持，请使用 ZIP、TAR 或 TAR.GZ。",
            Self::ArchiveLimit => "压缩包超过限制（1 万项或 2 GiB）。",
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
    pub options: TransferOptions,
    pub dir: bool,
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
    Paused,
    Skipped,
    Canceling,
    Committing,
    Done,
    Failed(Problem),
}

impl State {
    pub fn active(self) -> bool {
        !matches!(self, Self::Done | Self::Skipped | Self::Failed(_))
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Transfer {
    pub resumable: bool,
    pub skipped: u32,
    pub id: u64,
    pub session: crate::SessionId,
    pub target: crate::Target,
    pub plan: Plan,
    pub total: u64,
    pub bytes: u64,
    pub speed: u64,
    pub state: State,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Conflict {
    #[default]
    Stop,
    Skip,
    Replace,
    KeepBoth,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq)]
pub struct TransferOptions {
    pub conflict: Conflict,
    pub merge: bool,
    pub peer: Option<crate::SessionId>,
    pub resume: Option<u64>,
}

pub fn renamed(item: &FileItem, pattern: &str, index: usize) -> String {
    let name = &item.name;
    let split = name
        .rfind('.')
        .filter(|i| *i > 0 && !item.dir)
        .unwrap_or(name.len());
    let (stem, ext) = name.split_at(split);
    // Only expand placeholders from the pattern, not from a file name.
    let mut out = String::new();
    let mut rest = pattern;
    while !rest.is_empty() {
        if let Some(s) = rest.strip_prefix("{name}") {
            out.push_str(stem);
            rest = s;
        } else if let Some(s) = rest.strip_prefix("{ext}") {
            out.push_str(ext);
            rest = s;
        } else if let Some(s) = rest.strip_prefix("{n}") {
            out.push_str(&(index + 1).to_string());
            rest = s;
        } else {
            let c = rest.chars().next().unwrap();
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
        if out.len() > 1024 {
            break;
        }
    }
    out
}
