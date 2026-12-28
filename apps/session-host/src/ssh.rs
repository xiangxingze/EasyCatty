use crate::SharedTerminal;
use anyhow::{Result, bail};
use protocol::{Failure, Input, Size, Target};
use russh::{
    Channel, ChannelMsg, client,
    keys::{HashAlg, PublicKeyOrCertificate},
};
use std::{sync::Arc, time::Duration};
use tokio::{sync::mpsc, time::timeout};

struct ServerPin(String);

impl client::Handler for ServerPin {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // This prototype handles pinned plain keys only. No TOFU or certificate fallback.
        Ok(
            matches!(server, PublicKeyOrCertificate::PublicKey { key, .. }
            if key.fingerprint(HashAlg::Sha256).to_string() == self.0),
        )
    }
}

pub struct Session {
    _connection: client::Handle<ServerPin>,
    channel: Channel<client::Msg>,
}

// Only a verified handshake can be used for password authentication.
pub struct Verified {
    connection: client::Handle<ServerPin>,
    user: String,
}

impl Verified {
    pub async fn connect(target: Target) -> Result<Self, Failure> {
        target.validate().map_err(|_| Failure::Invalid)?;
        let mut config = client::Config::default();
        config.keepalive_interval = Some(Duration::from_secs(30));
        config.keepalive_max = 3;
        let connection = timeout(
            Duration::from_secs(20),
            client::connect(
                Arc::new(config),
                (target.host.as_str(), target.port),
                ServerPin(target.pin),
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
            user: target.user,
        })
    }

    pub async fn login(mut self, password: String) -> Result<Session, Failure> {
        if password.is_empty() || password.len() > 4096 {
            return Err(Failure::Invalid);
        }
        timeout(Duration::from_secs(30), async {
            let result = self
                .connection
                .authenticate_password(self.user, password)
                .await
                .map_err(|_| Failure::Unreachable)?;
            if !result.success() {
                return Err(Failure::Rejected);
            }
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
                _connection: self.connection,
                channel,
            })
        })
        .await
        .map_err(|_| Failure::Timeout)?
    }
}

impl Session {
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
