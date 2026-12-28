//! A single-use loopback SSH server. The PTY runs a fixed script, not a login shell.
use alacritty_terminal::{
    event::{OnResize, WindowSize},
    tty::{self, EventedReadWrite, Options, Shell},
};
use russh::{
    Channel, ChannelId, Pty,
    server::{self, Session},
};
use std::{
    io::{Read, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc;

pub struct Fixture {
    pub bash: PathBuf,
    pub dir: PathBuf,
    pub secret: String,
    pub public_key: Option<russh::keys::PublicKey>,
    pub authenticated: bool,
    pub events: Option<mpsc::Sender<Event>>,
    pub inputs: Arc<AtomicUsize>,
}

pub enum Event {
    Key(Vec<u8>),
    Resize(u32, u32),
}

fn size(cols: u32, rows: u32) -> WindowSize {
    WindowSize {
        num_cols: cols as u16,
        num_lines: rows as u16,
        cell_width: 9,
        cell_height: 21,
    }
}

impl server::Handler for Fixture {
    type Error = russh::Error;

    async fn auth_password(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<server::Auth, Self::Error> {
        if self.public_key.is_some()
            || user != "fixture"
            || password != self.secret
            || self.authenticated
        {
            return Ok(server::Auth::reject());
        }
        self.authenticated = true;
        Ok(server::Auth::Accept)
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: server::VerifiedPublicKey<'_>,
    ) -> Result<server::Auth, Self::Error> {
        if user != "fixture"
            || self.public_key.as_ref() != Some(key.public_key)
            || self.authenticated
        {
            return Ok(server::Auth::reject());
        }
        self.authenticated = true;
        Ok(server::Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        assert!(self.authenticated);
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
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        assert_eq!((cols, rows), (100, 30));
        session.channel_success(id)
    }

    async fn shell_request(
        &mut self,
        id: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let opts = Options {
            shell: Some(Shell::new(
                format!("\"{}\"", self.bash.display()),
                vec!["--noprofile".into(), "--norc".into(), "./fixture.sh".into()],
            )),
            working_directory: Some(self.dir.clone()),
            env: [
                ("HOME".into(), self.dir.to_string_lossy().into_owned()),
                ("BASH_ENV".into(), String::new()),
                ("ENV".into(), String::new()),
            ]
            .into(),
            ..Options::default()
        };
        let mut pty = tty::new(&opts, size(100, 30), 0).expect("ConPTY");
        let ssh = session.handle();
        let (tx, mut rx) = mpsc::channel(32);
        assert!(self.events.replace(tx).is_none());
        tokio::task::spawn_blocking(move || {
            let mut buf = [0; 8192];
            let mut pending = Vec::new();
            while !rx.is_closed() {
                while let Ok(event) = rx.try_recv() {
                    match event {
                        Event::Resize(c, r) => pty.on_resize(size(c, r)),
                        Event::Key(key) => pending.extend(key),
                    }
                }
                // The nonblocking ConPTY writer may temporarily accept zero bytes.
                if !pending.is_empty() {
                    let sent = pty.writer().write(&pending).unwrap();
                    pending.drain(..sent);
                }
                let n = pty.reader().read(&mut buf).unwrap();
                if n > 0 {
                    if tokio::runtime::Handle::current()
                        .block_on(ssh.data(id, buf[..n].to_vec()))
                        .is_err()
                    {
                        break;
                    }
                } else {
                    std::thread::sleep(Duration::from_millis(8));
                }
            }
        });
        session.channel_success(id)
    }

    async fn window_change_request(
        &mut self,
        _: ChannelId,
        c: u32,
        r: u32,
        _: u32,
        _: u32,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        assert_eq!((c, r), (89, 26));
        self.events
            .as_ref()
            .unwrap()
            .send(Event::Resize(c, r))
            .await
            .unwrap();
        Ok(())
    }

    async fn data(
        &mut self,
        _: ChannelId,
        bytes: &[u8],
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        // No other keys (including a replay of any earlier input) may reach the PTY.
        let n = self.inputs.fetch_add(1, Ordering::SeqCst);
        let expected = [
            "ab中文x",
            "\x7f",
            "\r",
            "\r",
            "\x1b[C",
            "iZ",
            "\x03",
            ":q!\r",
        ];
        assert!(
            expected.get(n).is_some_and(|s| s.as_bytes() == bytes) || n == 4 && bytes == b"\x1bOC"
        );
        self.events
            .as_ref()
            .unwrap()
            .send(Event::Key(bytes.to_vec()))
            .await
            .unwrap();
        Ok(())
    }
}
