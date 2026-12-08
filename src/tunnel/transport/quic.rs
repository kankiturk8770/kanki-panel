//! UDP-based transports for Kanki Tunnel: QUIC (quinn) and KCP (tokio_kcp).
//!
//! Both give a reliable, ordered byte stream over UDP, which is what the link's record layer and
//! the mux expect. QUIC brings its own TLS 1.3 (we skip certificate checks, because the token
//! handshake inside proves each side); KCP is a light reliable layer over raw UDP, fast on lossy
//! links. Neither opens a target itself — they only carry the encrypted tunnel, exactly like the
//! TCP and WebSocket transports.

use super::link::{Bag, BoxIo, Inbox, Raw, Res};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn::{ClientConfig, Endpoint, ServerConfig, TransportConfig};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

// ------------------------------------------------------------------ QUIC

/// One QUIC bidirectional stream, seen as a single AsyncRead + AsyncWrite.
pub struct QuicIo {
    send: quinn::SendStream,
    recv: quinn::RecvStream,
    // the connection is kept alive as long as the stream is
    _conn: quinn::Connection,
}

impl QuicIo {
    pub(super) fn new(
        send: quinn::SendStream,
        recv: quinn::RecvStream,
        conn: quinn::Connection,
    ) -> QuicIo {
        QuicIo {
            send,
            recv,
            _conn: conn,
        }
    }
}

/// 3.85: the connection goes with its stream (one stream per connection): it was left to the 45 s idle timeout,
/// holding the peer's slot and both ends' memory that long
impl Drop for QuicIo {
    fn drop(&mut self) {
        self._conn.close(0u32.into(), b"bye");
    }
}

impl AsyncRead for QuicIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        AsyncRead::poll_read(Pin::new(&mut self.recv), cx, buf)
    }
}

impl AsyncWrite for QuicIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        AsyncWrite::poll_write(Pin::new(&mut self.send), cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        AsyncWrite::poll_flush(Pin::new(&mut self.send), cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        AsyncWrite::poll_shutdown(Pin::new(&mut self.send), cx)
    }
}

fn transport_config() -> Arc<TransportConfig> {
    Arc::new(transport(64))
}

/// The server's: one link per connection, so the client may open one stream (more were each handed to the
/// engine and could each hold a handshake slot)
fn server_transport() -> Arc<TransportConfig> {
    Arc::new(transport(1))
}

fn transport(bidi: u32) -> TransportConfig {
    let mut t = TransportConfig::default();
    // keep the link alive through NAT / idle; the record keepalive also runs on top
    t.keep_alive_interval(Some(Duration::from_secs(8)));
    t.max_idle_timeout(Some(Duration::from_secs(45).try_into().unwrap()));
    // big flow-control windows so a fast burst on one stream is not stalled or reset
    t.stream_receive_window((8u32 * 1024 * 1024).into());
    t.receive_window((32u32 * 1024 * 1024).into());
    t.send_window(32 * 1024 * 1024);
    t.max_concurrent_bidi_streams(bidi.into());
    t.max_concurrent_uni_streams(0u32.into());
    // BBR, like hq: with Cubic a few percent of random loss (normal between Iran and abroad) cut a download
    // through the tunnel to almost nothing (lab, 3 % loss each way, 80 ms: 1.5 MB in 20 s against 14.5 on hq).
    // Only the sender's pacing changes: an older peer works with it as before.
    t.congestion_controller_factory(Arc::new(quinn::congestion::BbrConfig::default()));
    t
}

pub(crate) fn server_config(transport: Arc<TransportConfig>) -> Res<ServerConfig> {
    // a throwaway self-signed certificate with a randomized name (a fixed name is a scanner
    // fingerprint); identity is proven by the token handshake inside
    let ck = rcgen::generate_simple_self_signed(vec![super::link::random_cert_name()])?;
    let cert = rustls::pki_types::CertificateDer::from(ck.cert.der().to_vec());
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
        ck.key_pair.serialize_der(),
    ));
    let mut tls = rustls::ServerConfig::builder_with_provider(super::link::provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)?;
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let qsc = QuicServerConfig::try_from(tls)?;
    let mut cfg = ServerConfig::with_crypto(Arc::new(qsc));
    cfg.transport_config(transport);
    Ok(cfg)
}

pub(crate) fn client_config(transport: Arc<TransportConfig>) -> Res<ClientConfig> {
    let p = super::link::provider();
    let mut tls = rustls::ClientConfig::builder_with_provider(p.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(super::link::NoVerify(p)))
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let qcc = QuicClientConfig::try_from(tls)?;
    let mut cfg = ClientConfig::new(Arc::new(qcc));
    cfg.transport_config(transport);
    Ok(cfg)
}

/// Starts a QUIC listener on `0.0.0.0:port`. Every accepted connection is handled in a task of its
/// own, so a client that stalls its handshake cannot hold up the others.
pub async fn serve_quic(port: u16, out: Inbox, sem: Arc<Semaphore>) -> Res<Bag> {
    let addr: SocketAddr = format!("0.0.0.0:{}", port).parse()?;
    let endpoint = Endpoint::server(server_config(server_transport())?, addr)?;
    Ok(accept_loop(endpoint, out, sem))
}

/// How long the second copy of a lane payload waits on QUIC, so it travels in a packet of its own
const DUP_GAP_MS: u64 = 3;

/// The datagram lane of a QUIC connection (`dgram.rs`), carried by QUIC's own unreliable datagrams.
/// None when the other end does not take datagrams. The pumps end with the connection.
pub(super) fn quic_lane(conn: &quinn::Connection) -> Option<Arc<super::dgram::Port>> {
    let max = conn.max_datagram_size()?;
    let (port, end) = super::dgram::Port::pair_twice(max);
    let super::dgram::RelayEnd {
        out: mut lane_out,
        inbox,
    } = end;
    let c1 = conn.clone();
    // 3.85: the second copies wait in one bounded queue with one task (a task was spawned per payload)
    let (later_tx, mut later_rx) =
        tokio::sync::mpsc::channel::<(tokio::time::Instant, Vec<u8>)>(DUP_QUEUE);
    let c3 = conn.clone();
    tokio::spawn(async move {
        while let Some((at, w)) = later_rx.recv().await {
            tokio::time::sleep_until(at).await;
            if !send_lost_ok(&c3, w) {
                break;
            }
        }
    });
    tokio::spawn(async move {
        let mut last: Vec<u8> = vec![];
        while let Some(w) = lane_out.recv().await {
            // the second copy of a payload (`dgram::Port::pair_twice`): QUIC would put both in one
            // packet and a lost packet would take both, so it leaves a few ms later in its own
            if w == last {
                let at = tokio::time::Instant::now() + Duration::from_millis(DUP_GAP_MS);
                // a full queue: that copy is not sent (the first one went)
                if let Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) =
                    later_tx.try_send((at, w))
                {
                    break;
                }
                last.clear();
                continue;
            }
            last.clone_from(&w);
            if !send_lost_ok(&c1, w) {
                break;
            }
        }
    });
    let c2 = conn.clone();
    tokio::spawn(async move {
        while let Ok(b) = c2.read_datagram().await {
            // a full inbox drops the datagram, as UDP would; a closed one ends the pump
            if super::dgram::looks_like(&b)
                && matches!(
                    inbox.try_send(b.to_vec()),
                    Err(tokio::sync::mpsc::error::TrySendError::Closed(_))
                )
            {
                break;
            }
        }
    });
    Some(port)
}

/// Second copies waiting for their gap at most
const DUP_QUEUE: usize = 1024;

/// One lane datagram out: false when the connection is gone. Too big for the path right now, or datagrams off:
/// a lost datagram, like on UDP
fn send_lost_ok(c: &quinn::Connection, w: Vec<u8>) -> bool {
    !matches!(
        c.send_datagram(w.into()),
        Err(quinn::SendDatagramError::ConnectionLost(_))
    )
}

/// Accepts the connections of a QUIC endpoint (used by `quic` and by `hq`).
pub(super) fn accept_loop(endpoint: Endpoint, out: Inbox, sem: Arc<Semaphore>) -> Bag {
    let ep = endpoint.clone();
    let task = tokio::spawn(async move {
        while let Some(incoming) = ep.accept().await {
            let Ok(permit) = sem.clone().try_acquire_owned() else {
                incoming.refuse();
                continue;
            };
            tokio::spawn(serve_conn(incoming, out.clone(), permit));
        }
    });
    Bag {
        tasks: vec![task],
        endpoints: vec![endpoint],
    }
}

/// One QUIC connection: finishes its handshake, then hands its one stream to the engine (after swallowing the
/// priming byte). 3.85: one link per connection (every further stream was a link of its own, each taking a
/// handshake slot), and the semaphore permit is held until that link has outlived the token handshake or is gone
/// (it went back as soon as the stream was handed over, so a client that never sent a token was not counted).
async fn serve_conn(incoming: quinn::Incoming, out: Inbox, permit: OwnedSemaphorePermit) {
    let _permit = permit;
    let peer = incoming.remote_address().ip().to_string();
    let conn = match tokio::time::timeout(Duration::from_secs(12), incoming).await {
        Ok(Ok(c)) => c,
        _ => return,
    };
    let (send, mut recv) =
        match tokio::time::timeout(Duration::from_secs(12), conn.accept_bi()).await {
            Ok(Ok(x)) => x,
            _ => {
                conn.close(0u32.into(), b"bye");
                return;
            }
        };
    // swallow the one priming byte the dialer sent to open the stream
    let mut one = [0u8; QUIC_PRIME.len()];
    if !matches!(
        tokio::time::timeout(
            Duration::from_secs(12),
            AsyncReadExt::read_exact(&mut recv, &mut one)
        )
        .await,
        Ok(Ok(_))
    ) {
        conn.close(0u32.into(), b"bye");
        return;
    }
    let io: BoxIo = Box::new(QuicIo::new(send, recv, conn.clone()));
    let raw = match quic_lane(&conn) {
        Some(p) => Raw::Dg(io, p),
        None => Raw::Stream(io),
    };
    if out.send((raw, peer)).await.is_err() {
        return;
    }
    tokio::select! {
        _ = tokio::time::sleep(super::link::PROVEN_AFTER) => {}
        _ = conn.closed() => {}
    }
}

/// 3.85: a name lookup of a tunnel address, at most 5 s
pub(super) async fn resolve(remote: &str) -> Res<SocketAddr> {
    tokio::time::timeout(Duration::from_secs(5), tokio::net::lookup_host(remote))
        .await
        .map_err(|_| "the tunnel address did not resolve in time")??
        .next()
        .ok_or_else(|| "cannot resolve the tunnel address".into())
}

/// Opens the link's stream on a new connection and sends the prime (the stream only truly exists on the peer
/// once some bytes are sent), in at most 10 s; the connection is closed when that fails
pub(super) async fn open_primed(
    conn: &quinn::Connection,
) -> Res<(quinn::SendStream, quinn::RecvStream)> {
    use tokio::io::AsyncWriteExt;
    let opened = tokio::time::timeout(Duration::from_secs(10), async {
        let (mut send, recv) = conn.open_bi().await?;
        AsyncWriteExt::write_all(&mut send, QUIC_PRIME).await?;
        AsyncWriteExt::flush(&mut send).await?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>((send, recv))
    })
    .await;
    match opened {
        Ok(Ok(x)) => Ok(x),
        Ok(Err(e)) => {
            conn.close(0u32.into(), b"bye");
            Err(e)
        }
        Err(_) => {
            conn.close(0u32.into(), b"bye");
            Err("quic stream timeout".into())
        }
    }
}

/// Dials a QUIC server and opens one bidirectional stream (with the connection's datagram lane).
pub async fn dial(remote: &str, sni: &str) -> Res<Raw> {
    let addr = resolve(remote).await?;
    let bind: SocketAddr = if addr.is_ipv6() {
        "[::]:0".parse()?
    } else {
        "0.0.0.0:0".parse()?
    };
    let mut endpoint = Endpoint::client(bind)?;
    endpoint.set_default_client_config(client_config(transport_config())?);
    let name = if sni.is_empty() {
        "www.cloudflare.com"
    } else {
        sni
    };
    let conn = tokio::time::timeout(Duration::from_secs(12), endpoint.connect(addr, name)?)
        .await
        .map_err(|_| "quic connect timeout")??;
    let (send, recv) = open_primed(&conn).await?;
    let lane = quic_lane(&conn);
    let io: BoxIo = Box::new(QuicIo {
        send,
        recv,
        _conn: conn,
    });
    Ok(match lane {
        Some(p) => Raw::Dg(io, p),
        None => Raw::Stream(io),
    })
}

// ------------------------------------------------------------------ KCP

fn kcp_config() -> tokio_kcp::KcpConfig {
    tokio_kcp::KcpConfig {
        stream: true,
        nodelay: tokio_kcp::KcpNoDelayConfig::fastest(),
        // 1150 leaves room in the 1232-byte wire budget (salamander.rs MAX_WIRE) so the obfuscation
        // relay can add its random padding to full-size KCP datagrams too. With mtu 1350 every full
        // datagram was exactly 13 + 1350 = 1363 bytes on the wire — a fixed-size signature DPI can
        // recognise even though the KCP header itself is hidden.
        mtu: 1150,
        wnd_size: (1024, 1024),
        session_expire: Duration::from_secs(45),
        ..Default::default()
    }
}

/// Starts a KCP listener. KCP runs on a private loopback socket; the obfuscation relay owns the
/// public UDP port, so nothing with a KCP header is ever sent on the wire.
pub async fn serve_kcp(port: u16, token: &str, out: Inbox, sem: Arc<Semaphore>) -> Res<Bag> {
    let mut inner = tokio_kcp::KcpListener::bind(kcp_config(), "127.0.0.1:0").await?;
    let local = inner.local_addr()?;
    let obfs = super::obfs::server(port, token, local).await?;
    let task = tokio::spawn(async move {
        // the relay lives as long as this loop; when the loop is stopped the relay stops with it
        let ports = obfs.ports.clone();
        let _obfs = obfs;
        loop {
            let (stream, from) = match inner.accept().await {
                Ok(x) => x,
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                }
            };
            // bound half-open / concurrent sessions exactly like the QUIC listener: a permit is
            // held for the life of the stream, so a flood of handshakes cannot exhaust the server
            let Ok(permit) = sem.clone().try_acquire_owned() else {
                drop(stream);
                continue;
            };
            let io: BoxIo = Box::new(KcpHeld {
                stream,
                _permit: permit,
            });
            // the client's datagram lane comes with its stream (`dgram.rs`)
            let raw = match ports
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&from)
            {
                Some(p) => Raw::Dg(io, p),
                None => Raw::Stream(io),
            };
            if out.send((raw, "kcp".to_string())).await.is_err() {
                break;
            }
        }
    });
    Ok(Bag {
        tasks: vec![task],
        endpoints: vec![],
    })
}

/// A KCP server-side stream that keeps its semaphore permit until it is dropped.
pub(crate) struct KcpHeld {
    pub(crate) stream: tokio_kcp::KcpStream,
    pub(crate) _permit: OwnedSemaphorePermit,
}

impl AsyncRead for KcpHeld {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        AsyncRead::poll_read(Pin::new(&mut self.stream), cx, buf)
    }
}
impl AsyncWrite for KcpHeld {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        AsyncWrite::poll_write(Pin::new(&mut self.stream), cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        AsyncWrite::poll_flush(Pin::new(&mut self.stream), cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        AsyncWrite::poll_shutdown(Pin::new(&mut self.stream), cx)
    }
}

/// Dials a KCP server through the obfuscation relay (with its datagram lane).
pub async fn kcp_dial(remote: &str, token: &str) -> Res<Raw> {
    let addr = resolve(remote).await?;
    let obfs = super::obfs::client(addr, token).await?;
    let cfg = kcp_config();
    let stream = tokio::time::timeout(
        Duration::from_secs(12),
        tokio_kcp::KcpStream::connect(&cfg, obfs.local),
    )
    .await
    .map_err(|_| "kcp connect timeout")??;
    // keep the relay alive for the life of the stream
    let port = obfs.port.clone();
    Ok(Raw::Dg(
        Box::new(KcpIo {
            stream,
            _obfs: obfs,
        }),
        port,
    ))
}

/// A KCP stream that also owns its obfuscation relay.
pub struct KcpIo {
    stream: tokio_kcp::KcpStream,
    _obfs: super::obfs::ClientObfs,
}

impl AsyncRead for KcpIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        AsyncRead::poll_read(Pin::new(&mut self.stream), cx, buf)
    }
}
impl AsyncWrite for KcpIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        AsyncWrite::poll_write(Pin::new(&mut self.stream), cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        AsyncWrite::poll_flush(Pin::new(&mut self.stream), cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        AsyncWrite::poll_shutdown(Pin::new(&mut self.stream), cx)
    }
}

// the first byte sent by the QUIC dialer is swallowed by the server side before the handshake
pub const QUIC_PRIME: &[u8] = b"k";

#[cfg(test)]
mod tests {
    use super::*;

    /// 3.85: a QUIC connection holds its pending slot until its link outlives the handshake, or until it is gone
    /// (dropping the link now closes the connection at once)
    #[tokio::test]
    async fn the_slot_goes_back_when_the_link_is_proven_or_gone() {
        let port = 23911;
        let (tx, mut rx) = tokio::sync::mpsc::channel::<(Raw, String)>(4);
        let sem = Arc::new(Semaphore::new(1));
        let _bag = serve_quic(port, tx, sem.clone()).await.expect("listen");
        let remote = format!("127.0.0.1:{}", port);
        // a link that stays: the slot is taken, then given back once it is proven
        let client = dial(&remote, "").await.expect("dial");
        let (server, _) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("in time")
            .expect("link");
        assert_eq!(sem.available_permits(), 0);
        tokio::time::sleep(super::super::link::PROVEN_AFTER + Duration::from_millis(300)).await;
        assert_eq!(sem.available_permits(), 1);
        drop((client, server));
        // a link the engine drops at once (a failed handshake): the connection closes and the slot comes back
        // well before the 45 s idle timeout
        let client = dial(&remote, "").await.expect("dial");
        let (server, _) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("in time")
            .expect("link");
        assert_eq!(sem.available_permits(), 0);
        drop(server);
        let t0 = std::time::Instant::now();
        while sem.available_permits() == 0 && t0.elapsed() < Duration::from_secs(5) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(sem.available_permits(), 1);
        // and the client's side sees its connection closed
        let Raw::Dg(mut io, _) = client else {
            panic!("a QUIC link has its datagram lane")
        };
        let mut b = [0u8; 1];
        let r = tokio::time::timeout(Duration::from_secs(5), AsyncReadExt::read(&mut io, &mut b))
            .await
            .expect("closed in time");
        assert!(matches!(r, Ok(0) | Err(_)));
    }
}
