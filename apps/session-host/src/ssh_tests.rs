//! Synthetic SSH peers only: in-memory streams and single-use loopback sockets.
use super::*;
use russh::{
    ChannelId, Pty,
    keys::{Algorithm, PrivateKey},
    server,
};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Echo {
    auth: Arc<AtomicUsize>,
    public: Option<russh::keys::PublicKey>,
    shell: Option<ChannelId>,
}

impl Echo {
    fn new(auth: Arc<AtomicUsize>, public: Option<russh::keys::PublicKey>) -> Self {
        Self {
            auth,
            public,
            shell: None,
        }
    }
}

impl server::Handler for Echo {
    type Error = russh::Error;

    async fn auth_password(
        &mut self,
        _: &str,
        password: &str,
    ) -> Result<server::Auth, Self::Error> {
        self.auth.fetch_add(1, Ordering::Relaxed);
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
        self.auth.fetch_add(1, Ordering::Relaxed);
        Ok(if self.public.as_ref() == Some(key.public_key) {
            server::Auth::Accept
        } else {
            server::Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Result<(), Self::Error> {
        self.shell = Some(channel.id());
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        id: ChannelId,
        term: &str,
        cols: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        if term != "xterm" {
            return session.channel_failure(id);
        }
        assert_eq!(cols, u32::from(Size::INITIAL.cols));
        assert_eq!(rows, u32::from(Size::INITIAL.rows));
        session.channel_success(id)
    }

    async fn shell_request(
        &mut self,
        id: ChannelId,
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        session.xon_xoff_request(id, true)?;
        session.data(id, b"Welcome\r\n".to_vec())?;
        session.channel_success(id)
    }

    async fn data(
        &mut self,
        id: ChannelId,
        bytes: &[u8],
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        if self.shell == Some(id) {
            session.data(id, bytes.to_vec())
        } else {
            Ok(())
        }
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<server::Msg>,
        host_to_connect: &str,
        port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: server::ChannelOpenHandle,
        _session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let host = host_to_connect.to_owned();
        let port = port_to_connect as u16;
        match tokio::net::TcpStream::connect((host, port)).await {
            Ok(mut upstream) => {
                reply.accept().await;
                tokio::spawn(async move {
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
                });
            }
            Err(_) => {
                reply.reject(russh::ChannelOpenFailure::ConnectFailed).await;
            }
        }
        Ok(())
    }

    async fn tcpip_forward(
        &mut self,
        address: &str,
        port: &mut u32,
        session: &mut server::Session,
    ) -> Result<bool, Self::Error> {
        let bind = format!("{}:{}", address, *port);
        let Ok(listener) = tokio::net::TcpListener::bind(&bind).await else {
            return Ok(false);
        };
        let bound_port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        *port = u32::from(bound_port);
        let handle = session.handle();
        let addr = address.to_owned();
        tokio::spawn(async move {
            if let Ok((mut incoming, peer)) = listener.accept().await
                && let Ok(ch) = handle
                    .channel_open_forwarded_tcpip(
                        addr,
                        u32::from(bound_port),
                        peer.ip().to_string(),
                        u32::from(peer.port()),
                    )
                    .await
            {
                let mut stream = ch.into_stream();
                let _ = tokio::io::copy_bidirectional(&mut incoming, &mut stream).await;
            }
        });
        Ok(true)
    }

    async fn cancel_tcpip_forward(
        &mut self,
        _address: &str,
        _port: u32,
        _session: &mut server::Session,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

async fn handshake(
    trusted: bool,
    auth: Arc<AtomicUsize>,
    public: Option<russh::keys::PublicKey>,
) -> Result<Handshake, russh::Error> {
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let pin = if trusted {
        key.public_key().fingerprint(HashAlg::Sha256).to_string()
    } else {
        format!("SHA256:{}", "A".repeat(43))
    };
    let mut config = server::Config::default();
    config.window_size = 1024;
    config.keys.push(key);
    let (local, peer) = tokio::io::duplex(65536);
    tokio::spawn(async move {
        if let Ok(session) =
            server::run_stream(Arc::new(config), peer, Echo::new(auth, public)).await
        {
            let _ = session.await;
        }
    });
    let (handler, remote_forwards) = ServerPin::new(pin);
    let connection =
        client::connect_stream(Arc::new(client::Config::default()), local, handler).await?;
    Ok(Handshake {
        unconfirmed: None,
        connection,
        remote_forwards,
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
        assert_eq!(session.initial_output, b"Welcome\r\n");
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
async fn window_adjust_and_early_output_do_not_replace_the_shell_reply() {
    timeout(Duration::from_secs(8), async {
        let mut handshake = handshake(true, Arc::new(AtomicUsize::new(0)), None)
            .await
            .unwrap();
        handshake
            .authenticate_handle(Credential::Password("fixture".into()))
            .await
            .unwrap();
        let mut channel = handshake.connection.channel_open_session().await.unwrap();
        // More than half the peer's receive window forces WINDOW_ADJUST before its echo.
        let sent = vec![b'x'; 768];
        channel.data_bytes(sent.clone()).await.unwrap();
        channel.request_shell(true).await.unwrap();
        let mut early = Vec::new();
        expect_success(&mut channel, Some(&mut early))
            .await
            .unwrap();
        assert_eq!(early, [sent.as_slice(), b"Welcome\r\n"].concat());
        channel
            .request_pty(true, "unsupported", 80, 24, 0, 0, &[])
            .await
            .unwrap();
        assert!(expect_success(&mut channel, None).await.is_err());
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
async fn first_contact_needs_explicit_confirmation_before_any_password() {
    use std::net::Ipv4Addr;
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let pin = key.public_key().fingerprint(HashAlg::Sha256).to_string();
    let mut config = server::Config::default();
    config.keys.push(key);
    let config = Arc::new(config);
    let auth = Arc::new(AtomicUsize::new(0));
    let target = Target {
        host: Ipv4Addr::LOCALHOST.to_string(),
        port: listener.local_addr().unwrap().port(),
        user: "fixture".into(),
        pin: String::new(),
    };
    for accept in [false, true] {
        let connecting = tokio::spawn(Handshake::connect(target.clone()));
        let (sock, _) = listener.accept().await.unwrap();
        let _server = server::run_stream(config.clone(), sock, Echo::new(auth.clone(), None))
            .await
            .unwrap();
        let mut handshake = connecting.await.unwrap().unwrap();
        assert_eq!(handshake.unconfirmed(), Some(pin.as_str()));
        assert_eq!(auth.load(Ordering::Relaxed), 0);
        assert!(!handshake.confirm("wrong"));
        if accept {
            assert!(handshake.confirm(&pin));
            assert!(!handshake.confirm(&pin));
        }
        let result = handshake
            .login(Credential::Password("fixture".into()))
            .await;
        if accept {
            assert!(result.is_ok());
        } else {
            assert!(matches!(result, Err(Failure::Untrusted)));
        }
        assert_eq!(auth.load(Ordering::Relaxed), usize::from(accept));
    }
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
    let connecting = tokio::spawn(Handshake::connect(target));
    let (sock, _) = listener.accept().await.unwrap();
    let sock = sock.into_std().unwrap();
    let cut = sock.try_clone().unwrap();
    let mut cfg = server::Config::default();
    cfg.keys.push(key);
    let auth = Arc::new(AtomicUsize::new(0));
    let _server = server::run_stream(
        Arc::new(cfg),
        TcpStream::from_std(sock).unwrap(),
        Echo::new(auth.clone(), None),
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
    let connecting = tokio::spawn(Handshake::connect(target));
    let (_socket, _) = listener.accept().await.unwrap();
    assert!(matches!(connecting.await.unwrap(), Err(Failure::Timeout)));
}

#[tokio::test]
async fn tunnels_local_socks5_remote_and_jump_host_work_end_to_end() {
    use protocol::tunnels::{Mode, Rule};
    use std::net::Ipv4Addr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    // 1. Local TCP echo service for -L / -D / -R tests
    let echo_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let echo_port = echo_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = echo_listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 256];
                if let Ok(n) = s.read(&mut buf).await
                    && n > 0
                {
                    let _ = s.write_all(&buf[..n]).await;
                }
            });
        }
    });

    // 2. Bastion SSH session
    let auth = Arc::new(AtomicUsize::new(0));
    let verified = handshake(true, auth.clone(), None).await.unwrap();
    let bastion = verified
        .login(Credential::Password("fixture".into()))
        .await
        .unwrap_or_else(|_| panic!("bastion login failed"));
    let transport = bastion.transport();
    let mut mgr = crate::tunnels::Manager::default();

    // 3. Test -L Local Forward
    let free_l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let l_port = free_l.local_addr().unwrap().port();
    drop(free_l);
    let l_id = mgr
        .start(
            1,
            "bastion".into(),
            transport.clone(),
            Rule {
                mode: Mode::Local,
                bind_host: "127.0.0.1".into(),
                bind_port: l_port,
                target_host: "127.0.0.1".into(),
                target_port: echo_port,
            },
        )
        .await
        .unwrap();
    {
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, l_port))
            .await
            .unwrap();
        c.write_all(b"hello-L").await.unwrap();
        let mut buf = [0u8; 7];
        c.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"hello-L");
    }

    // 4. Test -D SOCKS5 Dynamic Proxy
    let free_d = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let d_port = free_d.local_addr().unwrap().port();
    drop(free_d);
    let d_id = mgr
        .start(
            1,
            "bastion".into(),
            transport.clone(),
            Rule {
                mode: Mode::Dynamic,
                bind_host: "127.0.0.1".into(),
                bind_port: d_port,
                target_host: String::new(),
                target_port: 0,
            },
        )
        .await
        .unwrap();
    {
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, d_port))
            .await
            .unwrap();
        c.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
        let mut reply = [0u8; 2];
        c.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply, [0x05, 0x00]);
        let mut req = vec![0x05, 0x01, 0x00, 0x01, 127, 0, 0, 1];
        req.extend_from_slice(&echo_port.to_be_bytes());
        c.write_all(&req).await.unwrap();
        let mut resp = [0u8; 10];
        c.read_exact(&mut resp).await.unwrap();
        assert_eq!(resp[1], 0x00);
        c.write_all(b"hello-D").await.unwrap();
        let mut buf = [0u8; 7];
        c.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"hello-D");
    }

    // 5. Test -R Remote Forward
    let free_r = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let r_port = free_r.local_addr().unwrap().port();
    drop(free_r);
    let r_id = mgr
        .start(
            1,
            "bastion".into(),
            transport.clone(),
            Rule {
                mode: Mode::Remote,
                bind_host: "127.0.0.1".into(),
                bind_port: r_port,
                target_host: "127.0.0.1".into(),
                target_port: echo_port,
            },
        )
        .await
        .unwrap();
    {
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, r_port))
            .await
            .unwrap();
        c.write_all(b"hello-R").await.unwrap();
        let mut buf = [0u8; 7];
        c.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"hello-R");
    }

    let snap = mgr.snapshot();
    assert_eq!(snap.len(), 3);
    assert!(snap.iter().all(|t| t.total_conns >= 1));
    assert!(mgr.stop(l_id));
    assert!(mgr.stop(d_id));
    assert!(mgr.stop(r_id));
    assert!(mgr.snapshot().is_empty());

    // 6. Test Jump Host (connect_via over bastion direct-tcpip to inner SSH server)
    let inner_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let inner_port = inner_listener.local_addr().unwrap().port();
    let inner_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let inner_pin = inner_key
        .public_key()
        .fingerprint(HashAlg::Sha256)
        .to_string();
    let mut inner_cfg = server::Config::default();
    inner_cfg.keys.push(inner_key);
    let inner_auth = Arc::new(AtomicUsize::new(0));
    let inner_auth_bg = inner_auth.clone();
    tokio::spawn(async move {
        if let Ok((sock, _)) = inner_listener.accept().await
            && let Ok(sess) =
                server::run_stream(Arc::new(inner_cfg), sock, Echo::new(inner_auth_bg, None)).await
        {
            let _ = sess.await;
        }
    });

    let mut inner_verified = Handshake::connect_via(
        &transport,
        Target {
            host: "127.0.0.1".into(),
            port: inner_port,
            user: "fixture".into(),
            pin: String::new(),
        },
    )
    .await
    .unwrap_or_else(|e| panic!("connect_via failed: {e:?}"));
    assert_eq!(inner_verified.unconfirmed(), Some(inner_pin.as_str()));
    assert_eq!(inner_auth.load(Ordering::Relaxed), 0);
    assert!(inner_verified.confirm(&inner_pin));
    let mut inner_session = inner_verified
        .login(Credential::Password("fixture".into()))
        .await
        .unwrap_or_else(|_| panic!("inner login failed"));
    inner_session
        .channel
        .data_bytes("跳板验证".as_bytes())
        .await
        .unwrap();
    let Some(ChannelMsg::Data { data }) = inner_session.channel.wait().await else {
        panic!("no jump echo")
    };
    assert_eq!(&data[..], "跳板验证".as_bytes());
    assert_eq!(inner_auth.load(Ordering::Relaxed), 1);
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
