use crate::SharedTerminal;
use anyhow::{Result, bail};
use protocol::{Credential, Failure, Input, Size, Target};
use russh::{
    Channel, ChannelMsg, client,
    keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex as StdMutex},
    time::Duration,
};
use tokio::{sync::mpsc, time::timeout};

type RemoteMap =
    Arc<StdMutex<HashMap<(String, u16), (String, u16, Arc<crate::tunnels::Counters>)>>>;

pub(crate) struct ServerPin {
    pin: String,
    remote_forwards: RemoteMap,
}

impl ServerPin {
    fn new(pin: String) -> (Self, RemoteMap) {
        let remote_forwards = Arc::new(StdMutex::new(HashMap::new()));
        (
            Self {
                pin,
                remote_forwards: remote_forwards.clone(),
            },
            remote_forwards,
        )
    }
}

impl client::Handler for ServerPin {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // This prototype handles pinned plain keys only. No TOFU or certificate fallback.
        Ok(
            matches!(server, PublicKeyOrCertificate::PublicKey { key, .. }
            if key.fingerprint(HashAlg::Sha256).to_string() == self.pin),
        )
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<client::Msg>,
        connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let port = connected_port as u16;
        let found = {
            let map = self.remote_forwards.lock().unwrap();
            map.get(&(connected_address.to_owned(), port))
                .or_else(|| map.get(&("127.0.0.1".to_owned(), port)))
                .or_else(|| map.get(&("0.0.0.0".to_owned(), port)))
                .or_else(|| map.get(&(String::new(), port)))
                .cloned()
        };
        if let Some((target_host, target_port, counters)) = found {
            reply.accept().await;
            tokio::spawn(async move {
                if let Ok(local) = tokio::net::TcpStream::connect((target_host, target_port)).await
                {
                    crate::tunnels::relay(local, channel.into_stream(), counters).await;
                }
            });
        }
        Ok(())
    }
}

pub struct Session {
    connection: Arc<client::Handle<ServerPin>>,
    remote_forwards: RemoteMap,
    _jump: Option<Arc<client::Handle<ServerPin>>>,
    channel: Channel<client::Msg>,
}

// Only a verified handshake can be used for password authentication.
pub struct Verified {
    connection: client::Handle<ServerPin>,
    remote_forwards: RemoteMap,
    user: String,
}

impl Verified {
    pub async fn connect(target: Target) -> Result<Self, Failure> {
        target.validate().map_err(|_| Failure::Invalid)?;
        let mut config = client::Config::default();
        config.keepalive_interval = Some(Duration::from_secs(30));
        config.keepalive_max = 3;
        let (handler, remote_forwards) = ServerPin::new(target.pin);
        let connection = timeout(
            Duration::from_secs(20),
            client::connect(
                Arc::new(config),
                (target.host.as_str(), target.port),
                handler,
            ),
        )
        .await
        .map_err(|_| Failure::Timeout)?
        .map_err(|err| match err {
            russh::Error::UnknownKey => Failure::Untrusted,
            _ => Failure::Unreachable,
        })?;
        Ok(Self {
            connection,
            remote_forwards,
            user: target.user,
        })
    }

    pub async fn connect_via(transport: &Transport, target: Target) -> Result<Self, Failure> {
        target.validate().map_err(|_| Failure::Invalid)?;
        let tunnel = timeout(
            Duration::from_secs(20),
            transport.open_tcpip(&target.host, target.port, "127.0.0.1", 0),
        )
        .await
        .map_err(|_| Failure::Timeout)?
        .map_err(|_| Failure::Unreachable)?;
        let mut config = client::Config::default();
        config.keepalive_interval = Some(Duration::from_secs(30));
        config.keepalive_max = 3;
        let (handler, remote_forwards) = ServerPin::new(target.pin);
        let connection = timeout(
            Duration::from_secs(20),
            client::connect_stream(Arc::new(config), tunnel.into_stream(), handler),
        )
        .await
        .map_err(|_| Failure::Timeout)?
        .map_err(|err| match err {
            russh::Error::UnknownKey => Failure::Untrusted,
            _ => Failure::Unreachable,
        })?;
        Ok(Self {
            connection,
            remote_forwards,
            user: target.user,
        })
    }

    async fn authenticate_handle(
        connection: &mut client::Handle<ServerPin>,
        user: String,
        credential: Credential,
    ) -> Result<(), Failure> {
        let result = match credential {
            Credential::Password(password) => {
                if password.is_empty() || password.len() > 4096 {
                    return Err(Failure::Invalid);
                }
                connection.authenticate_password(user, password).await
            }
            Credential::EncryptedKey { path, passphrase } => {
                let key = tokio::task::spawn_blocking(move || unlock(path, passphrase))
                    .await
                    .map_err(|_| Failure::KeyFile)??;
                let hash = if key.algorithm().is_rsa() {
                    let hash = connection
                        .best_supported_rsa_hash()
                        .await
                        .map_err(|_| Failure::Unreachable)?;
                    Some(match hash {
                        Some(Some(alg)) => alg,
                        None => HashAlg::Sha256,
                        Some(None) => return Err(Failure::Rejected),
                    })
                } else {
                    None
                };
                connection
                    .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                    .await
            }
        }
        .map_err(|_| Failure::Unreachable)?;
        if !result.success() {
            return Err(Failure::Rejected);
        }
        Ok(())
    }

    pub async fn authenticate_jump(
        mut self,
        credential: Credential,
    ) -> Result<(Arc<client::Handle<ServerPin>>, Transport), Failure> {
        timeout(Duration::from_secs(30), async {
            Self::authenticate_handle(&mut self.connection, self.user, credential).await?;
            let handle = Arc::new(self.connection);
            let transport = Transport {
                handle: Arc::downgrade(&handle),
                remote_forwards: self.remote_forwards,
            };
            Ok((handle, transport))
        })
        .await
        .map_err(|_| Failure::Timeout)?
    }

    #[cfg(test)]
    pub async fn login(self, credential: Credential) -> Result<Session, Failure> {
        self.login_with_jump(credential, None).await
    }

    pub async fn login_with_jump(
        mut self,
        credential: Credential,
        jump: Option<Arc<client::Handle<ServerPin>>>,
    ) -> Result<Session, Failure> {
        timeout(Duration::from_secs(30), async {
            Self::authenticate_handle(&mut self.connection, self.user, credential).await?;
            let mut channel = self
                .connection
                .channel_open_session()
                .await
                .map_err(|_| Failure::Shell)?;
            let size = Size::INITIAL;
            channel
                .request_pty(true, "xterm", size.cols.into(), size.rows.into(), 0, 0, &[])
                .await
                .map_err(|_| Failure::Shell)?;
            expect_success(&mut channel)
                .await
                .map_err(|_| Failure::Shell)?;
            channel
                .request_shell(true)
                .await
                .map_err(|_| Failure::Shell)?;
            expect_success(&mut channel)
                .await
                .map_err(|_| Failure::Shell)?;
            Ok(Session {
                connection: Arc::new(self.connection),
                remote_forwards: self.remote_forwards,
                _jump: jump,
                channel,
            })
        })
        .await
        .map_err(|_| Failure::Timeout)?
    }
}

// Only a locally selected, passphrase-encrypted OpenSSH key is accepted.
// No agent, implicit default identity, or password fallback.
fn unlock(path: String, passphrase: String) -> Result<PrivateKey, Failure> {
    use std::path::{Component, Path, Prefix};
    let path = Path::new(&path);
    if !path.is_absolute()
        || !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
        || passphrase.is_empty()
        || passphrase.len() > 4096
    {
        return Err(Failure::KeyFile);
    }
    let metadata = path.metadata().map_err(|_| Failure::KeyFile)?;
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return Err(Failure::KeyFile);
    }
    let key = PrivateKey::read_openssh_file(path).map_err(|_| Failure::KeyFile)?;
    if !key.is_encrypted() {
        return Err(Failure::KeyFile);
    }
    key.decrypt(passphrase).map_err(|_| Failure::KeyFile)
}

#[derive(Clone)]
pub struct Transport {
    handle: std::sync::Weak<client::Handle<ServerPin>>,
    remote_forwards: RemoteMap,
}

impl Transport {
    pub fn is_closed(&self) -> bool {
        self.handle.upgrade().is_none_or(|h| h.is_closed())
    }

    pub async fn open_tcpip(
        &self,
        host: &str,
        port: u16,
        originator_addr: &str,
        originator_port: u16,
    ) -> Result<Channel<client::Msg>, String> {
        let link = self
            .handle
            .upgrade()
            .ok_or_else(|| "SSH 会话已断开。".to_owned())?;
        link.channel_open_direct_tcpip(
            host,
            u32::from(port),
            originator_addr,
            u32::from(originator_port),
        )
        .await
        .map_err(|e| format!("无法打开 SSH 隧道通道：{e}"))
    }

    pub async fn start_remote_forward(
        &self,
        bind_host: &str,
        bind_port: u16,
        target_host: String,
        target_port: u16,
        counters: Arc<crate::tunnels::Counters>,
    ) -> Result<u16, String> {
        let link = self
            .handle
            .upgrade()
            .ok_or_else(|| "SSH 会话已断开。".to_owned())?;
        let bound = link
            .tcpip_forward(bind_host, u32::from(bind_port))
            .await
            .map_err(|e| format!("服务器拒绝远程端口转发 {bind_host}:{bind_port}：{e}"))?;
        let actual_port = if bound > 0 { bound as u16 } else { bind_port };
        self.remote_forwards.lock().unwrap().insert(
            (bind_host.to_owned(), actual_port),
            (target_host, target_port, counters),
        );
        Ok(actual_port)
    }

    pub async fn stop_remote_forward(&self, bind_host: &str, bind_port: u16) {
        self.remote_forwards
            .lock()
            .unwrap()
            .remove(&(bind_host.to_owned(), bind_port));
        if let Some(link) = self.handle.upgrade() {
            let _ = link
                .cancel_tcpip_forward(bind_host, u32::from(bind_port))
                .await;
        }
    }

    pub async fn sftp(&self) -> Result<russh_sftp::client::SftpSession, protocol::files::Problem> {
        use protocol::files::Problem;
        let link = self.handle.upgrade().ok_or(Problem::Disconnected)?;
        let mut channel = link
            .channel_open_session()
            .await
            .map_err(|_| Problem::Disconnected)?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|_| Problem::Unavailable)?;
        expect_success(&mut channel)
            .await
            .map_err(|_| Problem::Unavailable)?;
        russh_sftp::client::SftpSession::new(channel.into_stream())
            .await
            .map_err(|_| Problem::Unavailable)
    }

    /// Runs a command on an independent SSH exec channel without touching the interactive PTY.
    pub async fn exec_command(
        &self,
        command: &str,
        max_bytes: usize,
        timeout_secs: u64,
    ) -> Result<protocol::ExecResult, String> {
        let link = self
            .handle
            .upgrade()
            .ok_or_else(|| "SSH 会话已断开。".to_owned())?;
        tokio::time::timeout(Duration::from_secs(timeout_secs), async move {
            let mut channel = link
                .channel_open_session()
                .await
                .map_err(|_| "无法打开 SSH 执行通道。".to_owned())?;
            channel
                .exec(true, command)
                .await
                .map_err(|_| "服务器未接受命令执行请求。".to_owned())?;
            let mut out = Vec::new();
            let mut err = Vec::new();
            let mut exit_code = None;
            let mut truncated = false;
            while let Some(msg) = channel.wait().await {
                match msg {
                    ChannelMsg::Data { data } => {
                        let remain = max_bytes.saturating_sub(out.len());
                        if remain > 0 {
                            out.extend_from_slice(&data[..data.len().min(remain)]);
                        }
                        if data.len() > remain {
                            truncated = true;
                        }
                    }
                    ChannelMsg::ExtendedData { data, ext } if ext == 1 => {
                        let remain = max_bytes.saturating_sub(err.len());
                        if remain > 0 {
                            err.extend_from_slice(&data[..data.len().min(remain)]);
                        }
                        if data.len() > remain {
                            truncated = true;
                        }
                    }
                    ChannelMsg::ExitStatus { exit_status } => {
                        exit_code = Some(exit_status as i32);
                    }
                    ChannelMsg::Eof | ChannelMsg::Close => break,
                    _ => {}
                }
            }
            Ok(protocol::ExecResult {
                stdout: String::from_utf8_lossy(&out).into_owned(),
                stderr: String::from_utf8_lossy(&err).into_owned(),
                exit_code,
                truncated,
            })
        })
        .await
        .map_err(|_| format!("命令执行超时（>{timeout_secs}s）。"))?
    }

    /// Runs a read-only command on an independent SSH exec channel without touching the interactive PTY.
    pub async fn exec_capture(&self, command: &str, max_bytes: usize) -> Result<String, String> {
        self.exec_command(command, max_bytes, 8)
            .await
            .map(|r| r.stdout)
    }
}

impl Session {
    pub fn transport(&self) -> Transport {
        Transport {
            handle: Arc::downgrade(&self.connection),
            remote_forwards: self.remote_forwards.clone(),
        }
    }

    pub async fn run(
        mut self,
        screen: SharedTerminal,
        mut input: mpsc::Receiver<Input>,
    ) -> Result<()> {
        loop {
            tokio::select! {
                event = self.channel.wait() => match event {
                    Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                        screen.lock().await.feed(&data);
                    }
                    Some(ChannelMsg::Eof | ChannelMsg::Close) | None => break,
                    _ => {}
                },
                cmd = input.recv() => match cmd {
                    Some(Input::Resize(size)) => {
                        let size = size.bounded();
                        self.channel.window_change(size.cols.into(), size.rows.into(), 0, 0).await?;
                        screen.lock().await.resize(size);
                    }
                    Some(Input::Arrow(dir)) => {
                        let text = screen.lock().await.arrow(dir);
                        self.channel.data_bytes(text.into_bytes()).await?;
                    }
                    Some(Input::Text(text)) => self.channel.data_bytes(text.into_bytes()).await?,
                    None => break,
                }
            }
        }
        Ok(())
    }
}

async fn expect_success(channel: &mut Channel<client::Msg>) -> Result<()> {
    match channel.wait().await {
        Some(ChannelMsg::Success) => Ok(()),
        _ => bail!("Server did not accept the interactive terminal request"),
    }
}

#[cfg(test)]
#[path = "ssh_tests.rs"]
mod tests;
