//! Synthetic SSH peers only: in-memory streams and single-use loopback sockets.
use super::*;
use russh::{
    ChannelId, Pty,
    keys::{Algorithm, PrivateKey},
    server,
};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Echo(Arc<AtomicUsize>, Option<russh::keys::PublicKey>);
impl server::Handler for Echo {
    type Error = russh::Error;

    async fn auth_password(
        &mut self,
        _: &str,
        password: &str,
    ) -> Result<server::Auth, Self::Error> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(if password == "fixture" {
            server::Auth::Accept
        } else {
            server::Auth::reject()
        })
    }

    async fn auth_publickey(
        &mut self,
        _: &str,
        key: server::VerifiedPublicKey<'_>,
    ) -> Result<server::Auth, Self::Error> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(if self.1.as_ref() == Some(key.public_key) {
            server::Auth::Accept
        } else {
            server::Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        id: ChannelId,
        _: &str,
        cols: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        assert_eq!(cols, u32::from(Size::INITIAL.cols));
        assert_eq!(rows, u32::from(Size::INITIAL.rows));
        session.channel_success(id)
    }

    async fn shell_request(
        &mut self,
        id: ChannelId,
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(id)
    }

    async fn data(
        &mut self,
        id: ChannelId,
        bytes: &[u8],
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        session.data(id, bytes.to_vec())
    }
}

async fn handshake(
    trusted: bool,
    auth: Arc<AtomicUsize>,
    public: Option<russh::keys::PublicKey>,
) -> Result<Verified, russh::Error> {
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let pin = if trusted {
        key.public_key().fingerprint(HashAlg::Sha256).to_string()
    } else {
        format!("SHA256:{}", "A".repeat(43))
    };
    let mut config = server::Config::default();
    config.keys.push(key);
    let (local, peer) = tokio::io::duplex(65536);
    tokio::spawn(async move {
        if let Ok(session) = server::run_stream(Arc::new(config), peer, Echo(auth, public)).await {
            let _ = session.await;
        }
    });
    let connection =
        client::connect_stream(Arc::new(client::Config::default()), local, ServerPin(pin)).await?;
    Ok(Verified {
        connection,
        user: "fixture".into(),
    })
}

#[tokio::test]
async fn pin_mismatch_stops_before_authentication() {
    let auth = Arc::new(AtomicUsize::new(0));
    let result = timeout(Duration::from_secs(8), handshake(false, auth.clone(), None))
        .await
        .unwrap();
    assert!(matches!(result, Err(russh::Error::UnknownKey)));
    assert_eq!(auth.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn pinned_ssh_opens_one_pty_and_echoes_utf8() {
    let auth = Arc::new(AtomicUsize::new(0));
    timeout(Duration::from_secs(8), async {
        let verified = handshake(true, auth.clone(), None).await.unwrap();
        let mut session = verified
            .login(Credential::Password("fixture".into()))
            .await
            .unwrap_or_else(|_| panic!("login failed"));
        session.channel.data_bytes("测试".as_bytes()).await.unwrap();
        let Some(ChannelMsg::Data { data }) = session.channel.wait().await else {
            panic!("no echo")
        };
        assert_eq!(&data[..], "测试".as_bytes());
        assert_eq!(auth.load(Ordering::Relaxed), 1);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn rejected_password_does_not_retry() {
    let auth = Arc::new(AtomicUsize::new(0));
    let verified = handshake(true, auth.clone(), None).await.unwrap();
    let result = timeout(
        Duration::from_secs(6),
        verified.login(Credential::Password("wrong".into())),
    )
    .await
    .unwrap();
    assert!(matches!(result, Err(Failure::Rejected)));
    assert_eq!(auth.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn lost_tcp_connection_ends_session_without_relogin() {
    use std::net::{Ipv4Addr, Shutdown};
    use tokio::net::{TcpListener, TcpStream};
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let target = Target {
        host: Ipv4Addr::LOCALHOST.to_string(),
        port: listener.local_addr().unwrap().port(),
        user: "fixture".into(),
        pin: key.public_key().fingerprint(HashAlg::Sha256).to_string(),
    };
    let connecting = tokio::spawn(Verified::connect(target));
    let (sock, _) = listener.accept().await.unwrap();
    let sock = sock.into_std().unwrap();
    let cut = sock.try_clone().unwrap();
    let mut cfg = server::Config::default();
    cfg.keys.push(key);
    let auth = Arc::new(AtomicUsize::new(0));
    let _server = server::run_stream(
        Arc::new(cfg),
        TcpStream::from_std(sock).unwrap(),
        Echo(auth.clone(), None),
    )
    .await
    .unwrap();
    let Ok(verified) = connecting.await.unwrap() else {
        panic!("handshake")
    };
    let Ok(ssh) = verified.login(Credential::Password("fixture".into())).await else {
        panic!("login")
    };
    let (tx, rx) = mpsc::channel(8);
    let screen = Arc::new(tokio::sync::Mutex::new(crate::terminal::Terminal::new(
        false, tx,
    )));
    cut.shutdown(Shutdown::Both).unwrap();
    timeout(Duration::from_secs(4), ssh.run(screen, rx))
        .await
        .expect("disconnect not detected")
        .unwrap();
    assert_eq!(auth.load(Ordering::Relaxed), 1);
    assert!(
        timeout(Duration::from_millis(150), listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
#[ignore = "waits for the real 20-second SSH handshake deadline"]
async fn silent_tcp_peer_times_out() {
    use std::net::Ipv4Addr;
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let target = Target {
        host: Ipv4Addr::LOCALHOST.to_string(),
        port: listener.local_addr().unwrap().port(),
        user: "fixture".into(),
        pin: format!("SHA256:{}", "A".repeat(43)),
    };
    let connecting = tokio::spawn(Verified::connect(target));
    let (_socket, _) = listener.accept().await.unwrap();
    assert!(matches!(connecting.await.unwrap(), Err(Failure::Timeout)));
}

#[tokio::test]
async fn encrypted_key_login_and_local_unlock_failure() {
    use russh::keys::ssh_key::LineEnding;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("fixture.key");
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let secret = format!("{:032x}", rand::random::<u128>());
    let file = key
        .encrypt(&mut rand::rng(), &secret)
        .unwrap()
        .to_openssh(LineEnding::LF)
        .unwrap();
    std::fs::write(&path, file.as_bytes()).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    for valid in [false, true] {
        let verified = handshake(true, calls.clone(), Some(key.public_key().clone()))
            .await
            .unwrap();
        let choice = Credential::EncryptedKey {
            path: path.to_str().unwrap().to_owned(),
            passphrase: if valid {
                secret.clone()
            } else {
                "wrong".into()
            },
        };
        let login = verified.login(choice).await;
        if valid {
            assert!(login.is_ok());
        } else {
            assert!(matches!(login, Err(Failure::KeyFile)));
        }
        assert_eq!(calls.load(Ordering::Relaxed), usize::from(valid));
    }
}
