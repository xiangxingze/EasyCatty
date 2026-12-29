use crate::ssh;
use protocol::{
    SessionId,
    tunnels::{Mode, Rule, Tunnel},
};
use std::{
    net::{Ipv4Addr, Ipv6Addr},
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

#[derive(Default)]
pub struct Counters {
    active: AtomicU32,
    total: AtomicU64,
    bytes_in: AtomicU64,
    bytes_out: AtomicU64,
}

impl Counters {
    pub fn snapshot(&self) -> (u32, u64, u64, u64) {
        (
            self.active.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
            self.bytes_in.load(Ordering::Relaxed),
            self.bytes_out.load(Ordering::Relaxed),
        )
    }
}

pub async fn relay<A, B>(mut client: A, mut upstream: B, counters: Arc<Counters>)
where
    A: AsyncRead + AsyncWrite + Unpin,
    B: AsyncRead + AsyncWrite + Unpin,
{
    counters.active.fetch_add(1, Ordering::Relaxed);
    counters.total.fetch_add(1, Ordering::Relaxed);
    if let Ok((up, down)) = tokio::io::copy_bidirectional(&mut client, &mut upstream).await {
        counters.bytes_out.fetch_add(up, Ordering::Relaxed);
        counters.bytes_in.fetch_add(down, Ordering::Relaxed);
    }
    counters.active.fetch_sub(1, Ordering::Relaxed);
}

struct Entry {
    id: u64,
    session: SessionId,
    host_label: String,
    rule: Rule,
    counters: Arc<Counters>,
    task: Option<JoinHandle<()>>,
    remote_cleanup: Option<(ssh::Transport, String, u16)>,
}

impl Drop for Entry {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
        if let Some((transport, host, port)) = self.remote_cleanup.take() {
            tokio::spawn(async move {
                transport.stop_remote_forward(&host, port).await;
            });
        }
    }
}

#[derive(Default)]
pub struct Manager {
    next: u64,
    entries: Vec<Entry>,
}

impl Manager {
    pub async fn start(
        &mut self,
        session: SessionId,
        host_label: String,
        transport: ssh::Transport,
        mut rule: Rule,
    ) -> Result<u64, String> {
        rule.validate().map_err(|e| e.to_owned())?;
        if transport.is_closed() {
            return Err("所属 SSH 会话已断开，无法启动转发。".into());
        }
        let counters = Arc::new(Counters::default());
        let (task, remote_cleanup) = match rule.mode {
            Mode::Local => {
                let bind_addr = format!("{}:{}", rule.bind_host, rule.bind_port);
                let listener = TcpListener::bind(&bind_addr)
                    .await
                    .map_err(|e| format!("无法监听本地端口 {bind_addr}：{e}"))?;
                if let Ok(local_addr) = listener.local_addr() {
                    rule.bind_port = local_addr.port();
                }
                let target_host = rule.target_host.clone();
                let target_port = rule.target_port;
                let c = counters.clone();
                let task = tokio::spawn(async move {
                    while let Ok((stream, peer)) = listener.accept().await {
                        let transport = transport.clone();
                        let host = target_host.clone();
                        let c = c.clone();
                        tokio::spawn(async move {
                            if let Ok(ch) = transport
                                .open_tcpip(&host, target_port, &peer.ip().to_string(), peer.port())
                                .await
                            {
                                relay(stream, ch.into_stream(), c).await;
                            }
                        });
                    }
                });
                (Some(task), None)
            }
            Mode::Dynamic => {
                let bind_addr = format!("{}:{}", rule.bind_host, rule.bind_port);
                let listener = TcpListener::bind(&bind_addr)
                    .await
                    .map_err(|e| format!("无法监听 SOCKS5 端口 {bind_addr}：{e}"))?;
                if let Ok(local_addr) = listener.local_addr() {
                    rule.bind_port = local_addr.port();
                }
                rule.target_host.clear();
                rule.target_port = 0;
                let c = counters.clone();
                let task = tokio::spawn(async move {
                    while let Ok((stream, peer)) = listener.accept().await {
                        let transport = transport.clone();
                        let c = c.clone();
                        tokio::spawn(async move {
                            let _ = handle_socks5(stream, peer, transport, c).await;
                        });
                    }
                });
                (Some(task), None)
            }
            Mode::Remote => {
                let bound = transport
                    .start_remote_forward(
                        &rule.bind_host,
                        rule.bind_port,
                        rule.target_host.clone(),
                        rule.target_port,
                        counters.clone(),
                    )
                    .await?;
                rule.bind_port = bound;
                (None, Some((transport, rule.bind_host.clone(), bound)))
            }
        };
        self.next += 1;
        let id = self.next;
        self.entries.push(Entry {
            id,
            session,
            host_label,
            rule,
            counters,
            task,
            remote_cleanup,
        });
        Ok(id)
    }

    pub fn stop(&mut self, id: u64) -> bool {
        if let Some(pos) = self.entries.iter().position(|e| e.id == id) {
            self.entries.remove(pos);
            true
        } else {
            false
        }
    }

    pub fn stop_for_session(&mut self, session: SessionId) {
        self.entries.retain(|e| e.session != session);
    }

    pub fn snapshot(&self) -> Vec<Tunnel> {
        self.entries
            .iter()
            .map(|e| {
                let (active_conns, total_conns, bytes_in, bytes_out) = e.counters.snapshot();
                Tunnel {
                    id: e.id,
                    session: e.session,
                    host_label: e.host_label.clone(),
                    rule: e.rule.clone(),
                    active_conns,
                    total_conns,
                    bytes_in,
                    bytes_out,
                }
            })
            .collect()
    }
}

async fn handle_socks5(
    mut stream: TcpStream,
    peer: std::net::SocketAddr,
    transport: ssh::Transport,
    counters: Arc<Counters>,
) -> std::io::Result<()> {
    // Greeting: VER(1), NMETHODS(1), METHODS(1..=255)
    let mut head = [0u8; 2];
    stream.read_exact(&mut head).await?;
    if head[0] != 0x05 {
        return Ok(());
    }
    let mut methods = vec![0u8; head[1] as usize];
    stream.read_exact(&mut methods).await?;
    if !methods.contains(&0x00) {
        stream.write_all(&[0x05, 0xff]).await?;
        return Ok(());
    }
    stream.write_all(&[0x05, 0x00]).await?;

    // Request: VER(1), CMD(1), RSV(1), ATYP(1), DST.ADDR, DST.PORT(2)
    let mut req = [0u8; 4];
    stream.read_exact(&mut req).await?;
    if req[0] != 0x05 || req[1] != 0x01 {
        stream
            .write_all(&[0x05, 0x07, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
            .await?;
        return Ok(());
    }
    let dest_host = match req[3] {
        0x01 => {
            let mut ip = [0u8; 4];
            stream.read_exact(&mut ip).await?;
            Ipv4Addr::from(ip).to_string()
        }
        0x03 => {
            let len = stream.read_u8().await? as usize;
            let mut domain = vec![0u8; len];
            stream.read_exact(&mut domain).await?;
            String::from_utf8(domain).unwrap_or_default()
        }
        0x04 => {
            let mut ip = [0u8; 16];
            stream.read_exact(&mut ip).await?;
            Ipv6Addr::from(ip).to_string()
        }
        _ => {
            stream
                .write_all(&[0x05, 0x08, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                .await?;
            return Ok(());
        }
    };
    let dest_port = stream.read_u16().await?;
    if dest_host.is_empty() || dest_port == 0 {
        stream
            .write_all(&[0x05, 0x04, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
            .await?;
        return Ok(());
    }

    match transport
        .open_tcpip(&dest_host, dest_port, &peer.ip().to_string(), peer.port())
        .await
    {
        Ok(ch) => {
            stream
                .write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                .await?;
            relay(stream, ch.into_stream(), counters).await;
        }
        Err(_) => {
            stream
                .write_all(&[0x05, 0x05, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                .await?;
        }
    }
    Ok(())
}
