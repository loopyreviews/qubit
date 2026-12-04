//! Port forwarding: `-L` (local), `-R` (remote) and `-D` (SOCKS5), each over its own connection.

use crate::connect::{self, ConnectOptions, Connection, ForwardedChannel, Sink};
use crate::{ForwardEvent, ForwardSpec, SshConfig};
use anyhow::{Result, anyhow, bail};
use qubit_model::{ForwardKind, SshStatus};
use russh::{Channel, ChannelMsg, client};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};

const PUMP_BUF: usize = 32 * 1024;
const STATS_EVERY: Duration = Duration::from_millis(500);

struct Stats {
    up: AtomicU64,
    down: AtomicU64,
    active: AtomicU32,
    tx: mpsc::UnboundedSender<ForwardEvent>,
}

impl Stats {
    fn opened(&self) {
        let n = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.tx.send(ForwardEvent::ActiveConnections(n));
    }
    fn closed(&self) {
        let n = self.active.fetch_sub(1, Ordering::SeqCst).saturating_sub(1);
        let _ = self.tx.send(ForwardEvent::ActiveConnections(n));
    }
}

/// Counts a tunneled connection as active for as long as it lives.
struct ActiveGuard(Arc<Stats>);
impl ActiveGuard {
    fn new(stats: &Arc<Stats>) -> Self {
        stats.opened();
        Self(stats.clone())
    }
}
impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.closed();
    }
}

pub(crate) async fn run_forward(
    config: SshConfig,
    spec: ForwardSpec,
    tx: mpsc::UnboundedSender<ForwardEvent>,
    mut shutdown_rx: oneshot::Receiver<()>,
) {
    let sink = Sink::Forward(tx.clone());
    let (fwd_tx, fwd_rx) = mpsc::unbounded_channel::<ForwardedChannel>();
    let options = ConnectOptions {
        forwarded_tx: (spec.kind == ForwardKind::Remote).then_some(fwd_tx),
        keepalive_secs: if config.keepalive_secs == 0 {
            30
        } else {
            config.keepalive_secs
        },
    };
    let conn = tokio::select! {
        r = connect::connect(&config, &sink, None, options) => r,
        _ = &mut shutdown_rx => {
            let _ = tx.send(ForwardEvent::Status(SshStatus::Disconnected("Stopped".into())));
            let _ = tx.send(ForwardEvent::Stopped(None));
            return;
        }
    };
    let conn = match conn {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("{e:#}");
            let _ = tx.send(ForwardEvent::Status(SshStatus::Disconnected(msg.clone())));
            let _ = tx.send(ForwardEvent::Stopped(Some(msg)));
            return;
        }
    };
    let _ = tx.send(ForwardEvent::Status(SshStatus::Connected));

    let stats = Arc::new(Stats {
        up: AtomicU64::new(0),
        down: AtomicU64::new(0),
        active: AtomicU32::new(0),
        tx: tx.clone(),
    });

    let work = async {
        match spec.kind {
            ForwardKind::Local | ForwardKind::Dynamic => {
                serve_local(&conn, &spec, &stats, &tx).await
            }
            ForwardKind::Remote => serve_remote(&conn, &spec, &stats, &tx, fwd_rx).await,
        }
    };

    // Byte counters, throttled, plus dead-connection detection.
    let reporter = async {
        let mut last = (0u64, 0u64);
        loop {
            tokio::time::sleep(STATS_EVERY).await;
            let now = (
                stats.up.load(Ordering::Relaxed),
                stats.down.load(Ordering::Relaxed),
            );
            if now != last {
                last = now;
                let _ = tx.send(ForwardEvent::BytesTransferred {
                    up: now.0,
                    down: now.1,
                });
            }
            if conn.handle.is_closed() {
                return;
            }
        }
    };

    let outcome: Option<String> = tokio::select! {
        r = work => Some(match r { Ok(()) => "Connection closed".to_string(), Err(e) => format!("{e:#}") }),
        _ = reporter => Some("Connection to the server was lost".to_string()),
        _ = &mut shutdown_rx => None,
    };

    if spec.kind == ForwardKind::Remote && outcome.is_none() {
        let _ = conn
            .handle
            .cancel_tcpip_forward(spec.bind_address.clone(), spec.bind_port as u32)
            .await;
    }
    let _ = tx.send(ForwardEvent::BytesTransferred {
        up: stats.up.load(Ordering::Relaxed),
        down: stats.down.load(Ordering::Relaxed),
    });
    conn.disconnect().await;
    let status = outcome.clone().unwrap_or_else(|| "Stopped".into());
    let _ = tx.send(ForwardEvent::Status(SshStatus::Disconnected(status)));
    let _ = tx.send(ForwardEvent::Stopped(outcome));
}

fn bind_host(spec: &ForwardSpec) -> &str {
    match spec.bind_address.trim() {
        "" | "localhost" => "127.0.0.1",
        "*" => "0.0.0.0",
        other => other,
    }
}

async fn serve_local(
    conn: &Arc<Connection>,
    spec: &ForwardSpec,
    stats: &Arc<Stats>,
    tx: &mpsc::UnboundedSender<ForwardEvent>,
) -> Result<()> {
    let host = bind_host(spec);
    let listener = TcpListener::bind((host, spec.bind_port))
        .await
        .map_err(|e| anyhow!("Cannot listen on {host}:{}: {e}", spec.bind_port))?;
    let addr = listener.local_addr()?;
    let _ = tx.send(ForwardEvent::Listening(addr.to_string()));
    loop {
        let (sock, peer) = listener
            .accept()
            .await
            .map_err(|e| anyhow!("Listener failed: {e}"))?;
        let _ = sock.set_nodelay(true);
        let conn = conn.clone();
        let stats = stats.clone();
        let spec = spec.clone();
        tokio::spawn(async move {
            let _guard = ActiveGuard::new(&stats);
            let result = match spec.kind {
                ForwardKind::Dynamic => socks5(sock, peer, &conn, &stats).await,
                _ => {
                    match conn
                        .handle
                        .channel_open_direct_tcpip(
                            spec.remote_host.clone(),
                            spec.remote_port as u32,
                            peer.ip().to_string(),
                            peer.port() as u32,
                        )
                        .await
                    {
                        Ok(channel) => {
                            pump(sock, channel, &stats).await;
                            Ok(())
                        }
                        Err(e) => Err(anyhow!(
                            "{}:{} unreachable: {e}",
                            spec.remote_host,
                            spec.remote_port
                        )),
                    }
                }
            };
            drop(result);
        });
    }
}

async fn serve_remote(
    conn: &Arc<Connection>,
    spec: &ForwardSpec,
    stats: &Arc<Stats>,
    tx: &mpsc::UnboundedSender<ForwardEvent>,
    mut incoming: mpsc::UnboundedReceiver<ForwardedChannel>,
) -> Result<()> {
    let bind = if spec.bind_address.trim().is_empty() {
        "localhost".to_string()
    } else {
        spec.bind_address.clone()
    };
    let port = conn
        .handle
        .tcpip_forward(bind.clone(), spec.bind_port as u32)
        .await
        .map_err(|e| {
            anyhow!(
                "The server refused to listen on {bind}:{}: {e}",
                spec.bind_port
            )
        })?;
    let port = if spec.bind_port == 0 {
        port
    } else {
        spec.bind_port as u32
    };
    let _ = tx.send(ForwardEvent::Listening(format!("{bind}:{port}")));
    while let Some(fwd) = incoming.recv().await {
        let stats = stats.clone();
        let target = (spec.remote_host.clone(), spec.remote_port);
        tokio::spawn(async move {
            let connect = tokio::time::timeout(
                Duration::from_secs(10),
                TcpStream::connect((target.0.as_str(), target.1)),
            );
            match connect.await {
                Ok(Ok(sock)) => {
                    let _ = sock.set_nodelay(true);
                    fwd.reply.accept().await;
                    let _guard = ActiveGuard::new(&stats);
                    pump(sock, fwd.channel, &stats).await;
                }
                _ => {
                    fwd.reply
                        .reject(russh::ChannelOpenFailure::ConnectFailed)
                        .await
                }
            }
        });
    }
    bail!("Connection closed")
}

/// Shovel bytes both ways between a TCP socket and an SSH channel, honoring half-closes.
async fn pump(sock: TcpStream, channel: Channel<client::Msg>, stats: &Stats) {
    let (mut sock_r, mut sock_w) = sock.into_split();
    let (mut ch_r, ch_w) = channel.split();
    {
        let up = async {
            let mut buf = vec![0u8; PUMP_BUF];
            loop {
                match sock_r.read(&mut buf).await {
                    Ok(0) | Err(_) => {
                        let _ = ch_w.eof().await;
                        return;
                    }
                    Ok(n) => {
                        if ch_w.data(&buf[..n]).await.is_err() {
                            return;
                        }
                        stats.up.fetch_add(n as u64, Ordering::Relaxed);
                    }
                }
            }
        };
        let down = async {
            while let Some(msg) = ch_r.wait().await {
                match msg {
                    ChannelMsg::Data { data } => {
                        if sock_w.write_all(&data).await.is_err() {
                            return;
                        }
                        stats.down.fetch_add(data.len() as u64, Ordering::Relaxed);
                    }
                    ChannelMsg::Eof => {
                        let _ = sock_w.shutdown().await;
                    }
                    ChannelMsg::Close => return,
                    _ => {}
                }
            }
        };
        tokio::pin!(up);
        tokio::pin!(down);
        let mut up_done = false;
        loop {
            tokio::select! {
                _ = &mut up, if !up_done => up_done = true,
                _ = &mut down => break,
            }
        }
    }
    let _ = ch_w.close().await;
}

// ---------------------------------------------------------------------------------------------
// SOCKS5 (RFC 1928), CONNECT only, no authentication.
// ---------------------------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SocksTarget {
    Ip(IpAddr, u16),
    Domain(String, u16),
}

impl SocksTarget {
    fn host(&self) -> String {
        match self {
            SocksTarget::Ip(ip, _) => ip.to_string(),
            SocksTarget::Domain(d, _) => d.clone(),
        }
    }
    fn port(&self) -> u16 {
        match self {
            SocksTarget::Ip(_, p) | SocksTarget::Domain(_, p) => *p,
        }
    }
}

const SOCKS_OK: u8 = 0x00;
const SOCKS_GENERAL_FAILURE: u8 = 0x01;
const SOCKS_HOST_UNREACHABLE: u8 = 0x04;
const SOCKS_CONN_REFUSED: u8 = 0x05;
const SOCKS_CMD_UNSUPPORTED: u8 = 0x07;
const SOCKS_ATYP_UNSUPPORTED: u8 = 0x08;

/// Read the greeting and the request; returns the CONNECT target. Replies to errors itself.
pub(crate) async fn socks5_handshake<S>(sock: &mut S) -> Result<SocksTarget>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut head = [0u8; 2];
    sock.read_exact(&mut head).await?;
    if head[0] != 0x05 {
        bail!("not a SOCKS5 client (version {})", head[0]);
    }
    let mut methods = vec![0u8; head[1] as usize];
    sock.read_exact(&mut methods).await?;
    if !methods.contains(&0x00) {
        sock.write_all(&[0x05, 0xff]).await?;
        bail!("SOCKS client requires authentication");
    }
    sock.write_all(&[0x05, 0x00]).await?;

    let mut req = [0u8; 4];
    sock.read_exact(&mut req).await?;
    let (cmd, atyp) = (req[1], req[3]);
    let target = match atyp {
        0x01 => {
            let mut a = [0u8; 4];
            sock.read_exact(&mut a).await?;
            SocksTarget::Ip(IpAddr::V4(Ipv4Addr::from(a)), sock.read_u16().await?)
        }
        0x04 => {
            let mut a = [0u8; 16];
            sock.read_exact(&mut a).await?;
            SocksTarget::Ip(IpAddr::V6(Ipv6Addr::from(a)), sock.read_u16().await?)
        }
        0x03 => {
            let len = sock.read_u8().await? as usize;
            let mut d = vec![0u8; len];
            sock.read_exact(&mut d).await?;
            let domain = String::from_utf8(d).map_err(|_| anyhow!("invalid domain name"))?;
            SocksTarget::Domain(domain, sock.read_u16().await?)
        }
        _ => {
            socks5_reply(sock, SOCKS_ATYP_UNSUPPORTED).await?;
            bail!("unsupported SOCKS address type {atyp}");
        }
    };
    if cmd != 0x01 {
        socks5_reply(sock, SOCKS_CMD_UNSUPPORTED).await?;
        bail!("unsupported SOCKS command {cmd}");
    }
    Ok(target)
}

async fn socks5_reply<S: tokio::io::AsyncWrite + Unpin>(sock: &mut S, code: u8) -> Result<()> {
    sock.write_all(&[0x05, code, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
        .await?;
    Ok(())
}

async fn socks5(
    mut sock: TcpStream,
    peer: SocketAddr,
    conn: &Arc<Connection>,
    stats: &Stats,
) -> Result<()> {
    let target = tokio::time::timeout(Duration::from_secs(30), socks5_handshake(&mut sock))
        .await
        .map_err(|_| anyhow!("SOCKS handshake timed out"))??;
    match conn
        .handle
        .channel_open_direct_tcpip(
            target.host(),
            target.port() as u32,
            peer.ip().to_string(),
            peer.port() as u32,
        )
        .await
    {
        Ok(channel) => {
            socks5_reply(&mut sock, SOCKS_OK).await?;
            pump(sock, channel, stats).await;
            Ok(())
        }
        Err(e) => {
            let code = match &e {
                russh::Error::ChannelOpenFailure(russh::ChannelOpenFailure::ConnectFailed) => {
                    SOCKS_CONN_REFUSED
                }
                russh::Error::ChannelOpenFailure(_) => SOCKS_HOST_UNREACHABLE,
                _ => SOCKS_GENERAL_FAILURE,
            };
            let _ = socks5_reply(&mut sock, code).await;
            Err(anyhow!(
                "{}:{} unreachable: {e}",
                target.host(),
                target.port()
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn handshake(bytes: Vec<u8>) -> (Result<SocksTarget>, Vec<u8>) {
        let (mut client, mut server) = tokio::io::duplex(1024);
        client.write_all(&bytes).await.unwrap();
        let r = socks5_handshake(&mut server).await;
        drop(server);
        let mut out = Vec::new();
        client.read_to_end(&mut out).await.unwrap();
        (r, out)
    }

    #[tokio::test]
    async fn socks5_parsing() {
        // IPv4 CONNECT 10.1.2.3:8080
        let (r, out) = handshake(vec![5, 1, 0, 5, 1, 0, 1, 10, 1, 2, 3, 0x1f, 0x90]).await;
        assert_eq!(
            r.unwrap(),
            SocksTarget::Ip("10.1.2.3".parse().unwrap(), 8080)
        );
        assert_eq!(out, [5, 0]);

        // Domain CONNECT example.com:443
        let mut req = vec![5, 2, 2, 0, 5, 1, 0, 3, 11];
        req.extend_from_slice(b"example.com");
        req.extend_from_slice(&443u16.to_be_bytes());
        let (r, _) = handshake(req).await;
        assert_eq!(r.unwrap(), SocksTarget::Domain("example.com".into(), 443));

        // IPv6 CONNECT [::1]:22
        let mut req = vec![5, 1, 0, 5, 1, 0, 4];
        req.extend_from_slice(&Ipv6Addr::LOCALHOST.octets());
        req.extend_from_slice(&22u16.to_be_bytes());
        let (r, _) = handshake(req).await;
        assert_eq!(
            r.unwrap(),
            SocksTarget::Ip(IpAddr::V6(Ipv6Addr::LOCALHOST), 22)
        );

        // BIND is refused with "command not supported".
        let (r, out) = handshake(vec![5, 1, 0, 5, 2, 0, 1, 1, 1, 1, 1, 0, 80]).await;
        assert!(r.is_err());
        assert_eq!(&out[..4], &[5, 0, 5, SOCKS_CMD_UNSUPPORTED]);

        // Username/password only: no acceptable method.
        let (r, out) = handshake(vec![5, 1, 2]).await;
        assert!(r.is_err());
        assert_eq!(out, [5, 0xff]);

        // SOCKS4 is rejected.
        let (r, _) = handshake(vec![4, 1, 0, 80, 1, 2, 3, 4, 0]).await;
        assert!(r.is_err());
    }
}
