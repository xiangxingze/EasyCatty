//! One UI per host. Reattaching sends the latest screen, never a transcript of inputs.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub mod files;
pub mod metrics;
#[cfg(windows)]
pub mod pipe;
pub mod tunnels;

/// Private profile and terminal logs must never fall back to a shared temp directory.
pub fn data_dir() -> io::Result<std::path::PathBuf> {
    use std::{env, fs::DirBuilder, path::PathBuf};
    #[cfg(windows)]
    let root = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let root =
        env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"));
    #[cfg(all(unix, not(target_os = "macos")))]
    let root = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    let dir = root
        .filter(|p| p.is_absolute())
        .ok_or(io::ErrorKind::NotFound)?
        .join("EasyCatty");
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&dir)?;
    Ok(dir)
}

const VERSION: u8 = 18;
pub const BACKGROUND: u32 = 0x1c1f26;
const MAX_FRAME: usize = 3 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecResult {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i32>,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Size {
    pub const INITIAL: Self = Self {
        cols: 100,
        rows: 30,
    };

    pub fn bounded(self) -> Self {
        Self {
            cols: self.cols.clamp(12, 320),
            rows: self.rows.clamp(4, 120),
        }
    }
}

// Do not derive Debug: a message may carry credentials or terminal contents.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub pin: String,
}

impl Target {
    pub fn validate(&self) -> Result<(), &'static str> {
        self.validate_profile()?;
        if self.pin.is_empty() {
            return Err("尚未确认服务器指纹。");
        }
        Ok(())
    }

    // A profile may be saved before its first handshake, but not with a malformed pin.
    pub fn validate_profile(&self) -> Result<(), &'static str> {
        if self.host.is_empty()
            || self.host.len() > 255
            || self.host.contains(['@', '/', '\\'])
            || self
                .host
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err("请填写主机名或 IP 地址，不要包含用户名或协议。");
        }
        if self.port == 0 {
            return Err("端口必须在 1 到 65535 之间。");
        }
        if self.user.trim().is_empty()
            || self.user.len() > 256
            || self.user.chars().any(char::is_control)
        {
            return Err("请填写有效的登录用户名。");
        }
        if !self.pin.is_empty()
            && !self.pin.strip_prefix("SHA256:").is_some_and(|s| {
                s.len() == 43
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
            })
        {
            return Err("请输入从可信渠道取得的完整 SHA256 主机指纹。");
        }
        Ok(())
    }
}

// IDs are never reused during one host's lifetime. Input is always addressed,
// never implicitly delivered to whichever tab was selected most recently.
pub type SessionId = u64;

#[derive(Serialize, Deserialize, Clone)]
pub struct Connection {
    pub target: Target,
    pub identity: Option<i64>,
    pub profile: Option<i64>,
    #[serde(default)]
    pub jump: Option<Target>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Tab {
    pub id: SessionId,
    pub connection: Option<Connection>,
    pub online: bool,
    #[serde(default)]
    pub local: bool,
    #[serde(default)]
    pub log_file: Option<String>,
}

impl Tab {
    pub fn label(&self) -> &str {
        if let Some(c) = &self.connection {
            c.target.host.as_str()
        } else if self.local {
            "本地终端"
        } else {
            "离线演示"
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SplitAxis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Split {
    pub axis: SplitAxis,
    pub first: SessionId,
    pub second: SessionId,
}

impl Split {
    pub fn other(self, id: SessionId) -> Option<SessionId> {
        if self.first == self.second {
            return None;
        }
        if id == self.first {
            Some(self.second)
        } else if id == self.second {
            Some(self.first)
        } else {
            None
        }
    }
}

#[derive(Serialize, Deserialize)]
pub enum Request {
    New,
    Select(SessionId),
    SetSplit(Option<Split>),
    Close(SessionId),
    Demo,
    Local,
    Connect(Connection),
    TrustHost { target: Target, jump: bool },
    Authenticate(Credential),
    Cancel,
    Key(SessionId, Input),
    View(SessionId, View),
    ToggleLog(SessionId),
    Browse(SessionId, files::Browse),
    ReadFile(SessionId, u64, String),
    WriteFile(SessionId, u64, String, String, Option<u32>),
    PollMetrics(SessionId),
    ExecCommand(SessionId, u64, String),
    Transfer(SessionId, files::Plan, bool),
    CancelTransfer(u64),
    PauseTransfer(u64, bool),
    StartTunnel(SessionId, tunnels::Rule),
    StopTunnel(u64),
    End,
}

// Local viewport operations are never sent to an SSH channel.
#[derive(Serialize, Deserialize)]
pub enum View {
    Scroll(i16),
    Bottom,
    Find { text: String, older: bool },
    Clear,
}

#[derive(Serialize, Deserialize)]
pub enum Credential {
    Password(String),
    EncryptedKey { path: String, passphrase: String },
}

#[derive(Serialize, Deserialize)]
pub enum Update {
    Form(Option<Failure>),
    HostKey {
        target: Target,
        jump: bool,
    },
    Password,
    JumpPassword(Target),
    RestoreSplit(Split),
    Layout(Vec<Tab>, Option<SessionId>),
    Folder(
        SessionId,
        u64,
        files::Side,
        Result<files::Folder, files::Problem>,
    ),
    FileContent(SessionId, u64, Result<files::TextFile, files::Problem>),
    FileSaved(SessionId, u64, Result<Option<u32>, files::Problem>),
    Metrics(SessionId, Result<metrics::Sample, String>),
    CommandResult(SessionId, u64, Result<ExecResult, String>),
    Transfers(Vec<files::Transfer>),
    FileError(files::Problem),
    Tunnels(Vec<tunnels::Tunnel>),
    TunnelError(String),
    Disconnected(SessionId),
    Frame(SessionId, Screen),
}

// Offsets are UTF-8 bytes; columns and widths are terminal cells, not glyph counts.
#[derive(Serialize, Deserialize, Clone)]
pub struct Span {
    pub start: u16,
    pub end: u16,
    pub col: u16,
    pub cells: u16,
    pub style: Style,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub fg: u32,
    pub bg: u32,
    pub bold: bool,
    pub underline: bool,
}

#[derive(Serialize, Deserialize, Debug)]
pub enum Failure {
    Invalid,
    Untrusted,
    Unreachable,
    Timeout,
    Rejected,
    KeyFile,
    SessionChannel,
    Pty,
    Shell,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub enum Input {
    Text(String),
    Resize(Size),
    Arrow(Direction),
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub enum Direction {
    Up,
    Down,
    Right,
    Left,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Screen {
    pub size: Size,
    pub cursor: Option<(u16, u16)>,
    pub lines: Vec<String>,
    pub spans: Vec<Vec<Span>>,
    pub demo: bool,
    pub offset: u32,
    pub history: u32,
    pub found: Option<bool>,
}

pub async fn send<W: AsyncWrite + Unpin, T: Serialize>(out: &mut W, value: &T) -> io::Result<()> {
    let body = rmp_serde::to_vec(value).map_err(io::Error::other)?;
    if body.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    out.write_u8(VERSION).await?;
    out.write_u32(body.len() as u32).await?;
    out.write_all(&body).await?;
    out.flush().await
}

pub async fn receive<T: DeserializeOwned>(input: &mut (impl AsyncRead + Unpin)) -> io::Result<T> {
    if input.read_u8().await? != VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "incompatible protocol",
        ));
    }
    let len = input.read_u32().await? as usize;
    if !(1..=MAX_FRAME).contains(&len) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid length"));
    }
    let mut body = vec![0; len];
    input.read_exact(&mut body).await?;
    rmp_serde::from_slice(&body).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_targets_without_connecting() {
        let mut target = Target {
            host: "example.invalid".into(),
            user: "demo".into(),
            port: 22,
            pin: format!("SHA256:{}", "A".repeat(43)),
        };
        assert!(target.validate().is_ok());
        target.port = 0;
        assert!(target.validate().is_err());
        target.port = 22;
        target.pin.clear();
        assert!(target.validate().is_err());
        assert!(target.validate_profile().is_ok());
        target.pin = "SHA256:bad".into();
        assert!(target.validate_profile().is_err());
    }

    #[tokio::test]
    async fn split_roundtrip_preserves_pane_order_and_axis() {
        let pair = Split {
            first: 17,
            second: 2,
            axis: SplitAxis::Vertical,
        };
        assert_eq!(pair.other(2), Some(17));
        assert_eq!(pair.other(3), None);
        let mut bytes = Vec::new();
        send(&mut bytes, &Request::SetSplit(Some(pair)))
            .await
            .unwrap();
        send(&mut bytes, &Update::RestoreSplit(pair)).await.unwrap();
        let mut src = bytes.as_slice();
        assert!(
            matches!(receive::<Request>(&mut src).await.unwrap(),Request::SetSplit(Some(p)) if p==pair)
        );
        assert!(
            matches!(receive::<Update>(&mut src).await.unwrap(),Update::RestoreSplit(p) if p==pair)
        );
        assert!(src.is_empty());
    }

    #[tokio::test]
    async fn preserves_message_boundaries() {
        let mut bytes = Vec::new();
        let text = Input::Text("测试\r".into());
        send(&mut bytes, &text).await.unwrap();
        send(&mut bytes, &Input::Resize(Size::INITIAL))
            .await
            .unwrap();
        let mut src = bytes.as_slice();
        assert_eq!(receive::<Input>(&mut src).await.unwrap(), text);
        assert_eq!(
            receive::<Input>(&mut src).await.unwrap(),
            Input::Resize(Size::INITIAL)
        );
        assert!(src.is_empty());
    }

    #[tokio::test]
    async fn rejects_unknown_version_and_oversized_or_truncated_frames() {
        for mut data in [
            &[0u8][..],
            &[VERSION, 255, 255, 255, 255],
            &[VERSION, 0, 0, 0, 5, 1],
        ] {
            assert!(receive::<Input>(&mut data).await.is_err());
        }
    }
}
