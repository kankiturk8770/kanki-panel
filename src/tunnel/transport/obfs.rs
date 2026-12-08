//! UDP obfuscation for KCP, so nothing on the wire looks like KCP.
//!
//! KCP's own 24-byte header is sent in the clear, which lets deep packet inspection recognise
//! "this is KCP" even though the payload is encrypted. To hide it, every UDP datagram is wrapped
//! with the same mask the `hq` transport uses (see `salamander.rs`):
//!
//!   [ 8-byte random salt ][ mask( pad length | random pad | kcp datagram ) ][ 8-byte HMAC ]
//!
//! The key comes from the tunnel token, so only the two ends can unwrap it; everyone else sees a
//! short random-looking UDP datagram with a varying length, and a datagram whose HMAC does not match
//! (forged, changed or cut) is dropped without any answer. We do this with a relay: KCP talks to a private loopback socket,
//! and this relay carries the bytes to the real peer, wrapping on the way out and unwrapping on
//! the way in. KCP and quinn stay unchanged.
//!
//! Both relays stop their tasks when they are dropped (a link that ends must not leave sockets and
//! tasks behind), and the server relay keeps a bounded table of peers that is cleaned up when a
//! peer goes quiet. A peer KCP never answered (a replayed datagram from a spoofed address, a client that
//! gave up) is *unproven*: few of them are kept, briefly, and the oldest makes room for a new one, so
//! replays cannot fill the table and lock real clients out.

use super::link::Res;
use super::salamander::Mask;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

/// most clients one server relay serves at the same time
const MAX_PEERS: usize = 1024;
/// a client that sent nothing for this long is forgotten
const PEER_IDLE: Duration = Duration::from_secs(90);
/// a peer KCP has not answered within this is forgotten
const UNPROVEN_IDLE: Duration = Duration::from_secs(10);
/// most unproven peers kept at a time (the oldest makes room for a new one)
const MAX_UNPROVEN: usize = 64;
/// how often quiet peers are looked for
const REAP_EVERY: Duration = Duration::from_secs(5);

/// Client side: binds a private loopback socket for KCP to dial, and relays to `remote` with
/// obfuscation. `local` is the loopback address KCP should connect to. The relay lives until this
/// guard is dropped.
pub struct ClientObfs {
    pub local: SocketAddr,
    /// the datagram lane of this link (`dgram.rs`)
    pub port: Arc<super::dgram::Port>,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for ClientObfs {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

pub async fn client(remote: SocketAddr, token: &str) -> Res<ClientObfs> {
    let mask = Arc::new(Mask::new(token));
    // socket that talks (obfuscated) to the real peer
    let bind: SocketAddr = if remote.is_ipv6() {
        "[::]:0".parse()?
    } else {
        "0.0.0.0:0".parse()?
    };
    let outer = Arc::new(UdpSocket::bind(bind).await?);
    outer.connect(remote).await?;
    // socket that KCP will talk to, in the clear, on loopback
    let inner = Arc::new(UdpSocket::bind("127.0.0.1:0").await?);
    let local = inner.local_addr()?;
    // KCP's loopback source address, learned from its first packet; shared with the inbound task
    let kcp_addr: Arc<Mutex<Option<SocketAddr>>> = Arc::new(Mutex::new(None));
    let (port, lane) = super::dgram::Port::pair_twice(super::dgram::MAX_WIRE);
    let super::dgram::RelayEnd {
        out: mut lane_out,
        inbox: lane_in,
    } = lane;
    // KCP and the datagram lane -> mask -> peer
    let (inner1, outer1, ka1, mask1) =
        (inner.clone(), outer.clone(), kcp_addr.clone(), mask.clone());
    let out_task = tokio::spawn(async move {
        let mut a = vec![0u8; 65535];
        let mut w: Vec<u8> = Vec::with_capacity(2048);
        loop {
            tokio::select! {
                r = inner1.recv_from(&mut a) => {
                    let Ok((n, from)) = r else { break };
                    *ka1.lock().unwrap_or_else(|e| e.into_inner()) = Some(from);
                    w.clear();
                    mask1.seal(&a[..n], &mut w);
                }
                Some(d) = lane_out.recv() => {
                    w.clear();
                    mask1.seal(&d, &mut w);
                }
            }
            if let Err(e) = outer1.send(&w).await {
                if !super::dgram::transient(&e) {
                    eprintln!("kcp obfs: sending to the server: {}", e);
                    break;
                }
            }
        }
    });
    // peer -> unmask -> KCP
    let in_task = tokio::spawn(async move {
        let mut b = vec![0u8; 65535];
        loop {
            let n = match outer.recv(&mut b).await {
                Ok(n) => n,
                // an ICMP "port unreachable" from a server that is not up yet, a full buffer: keep waiting
                Err(e) if super::dgram::transient(&e) => continue,
                Err(e) => {
                    eprintln!("kcp obfs: receiving from the server: {}", e);
                    break;
                }
            };
            let dst = *kcp_addr.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(dst) = dst {
                if let Some((s, e)) = mask.open(&mut b[..n]) {
                    super::dgram::deliver(
                        "kcp obfs",
                        b[s..e].to_vec(),
                        &lane_in,
                        &inner,
                        Some(dst),
                    )
                    .await;
                }
            }
        }
    });
    Ok(ClientObfs {
        local,
        port,
        tasks: vec![out_task, in_task],
    })
}

/// One real client as the KCP listener sees it: its own loopback socket, and the task that carries
/// KCP's answers back to the client.
struct Peer {
    sock: Arc<UdpSocket>,
    last: Instant,
    /// KCP answered this client at least once (set by its pump)
    proven: Arc<AtomicBool>,
    pump: JoinHandle<()>,
    /// where this client's datagram-lane payloads go (its link's session)
    lane_in: tokio::sync::mpsc::Sender<Vec<u8>>,
}

/// The datagram lane of each client, by the address the KCP listener sees it from
pub type Ports = Arc<Mutex<HashMap<SocketAddr, Arc<super::dgram::Port>>>>;

/// Server side: owns the public UDP socket, unwraps incoming datagrams and forwards them (in the
/// clear) to the local KCP listener, and wraps KCP's replies back out to the right peer. One relay
/// serves every client on the port, keyed by their address.
pub struct ServerObfs {
    tasks: Vec<JoinHandle<()>>,
    peers: Arc<Mutex<HashMap<SocketAddr, Peer>>>,
    pub ports: Ports,
}

impl Drop for ServerObfs {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
        for (_, p) in self.peers.lock().unwrap_or_else(|e| e.into_inner()).drain() {
            p.pump.abort();
        }
    }
}

/// KCP and the datagram lane -> mask -> client, for one client. The first answer KCP gives proves the peer.
async fn pump(
    sock: Arc<UdpSocket>,
    public: Arc<UdpSocket>,
    mask: Arc<Mask>,
    to: SocketAddr,
    mut lane_out: tokio::sync::mpsc::Receiver<Vec<u8>>,
    proven: Arc<AtomicBool>,
) {
    let mut b = vec![0u8; 65535];
    let mut w: Vec<u8> = Vec::with_capacity(2048);
    loop {
        tokio::select! {
            r = sock.recv(&mut b) => {
                let n = match r {
                    Ok(n) => n,
                    Err(e) if super::dgram::transient(&e) => continue,
                    Err(e) => {
                        eprintln!("kcp obfs: local KCP socket: {}", e);
                        break;
                    }
                };
                proven.store(true, Ordering::Relaxed);
                w.clear();
                mask.seal(&b[..n], &mut w);
            }
            Some(d) = lane_out.recv() => {
                w.clear();
                mask.seal(&d, &mut w);
            }
        }
        if let Err(e) = public.send_to(&w, to).await {
            if !super::dgram::transient(&e) {
                eprintln!("kcp obfs: sending to a client: {}", e);
                break;
            }
        }
    }
}

/// Forgets the peers that went quiet, whose pump ended, or that KCP never answered in time. Returns the
/// loopback addresses of the forgotten peers (their datagram lanes go too).
fn reap(peers: &mut HashMap<SocketAddr, Peer>, now: Instant) -> Vec<SocketAddr> {
    let mut gone = vec![];
    peers.retain(|_, p| {
        let idle = now.saturating_duration_since(p.last);
        let limit = if p.proven.load(Ordering::Relaxed) {
            PEER_IDLE
        } else {
            UNPROVEN_IDLE
        };
        let keep = !p.pump.is_finished() && idle < limit;
        if !keep {
            forget(p, &mut gone);
        }
        keep
    });
    gone
}

fn forget(p: &Peer, gone: &mut Vec<SocketAddr>) {
    p.pump.abort();
    if let Ok(a) = p.sock.local_addr() {
        gone.push(a);
    }
}

/// Makes room for one new peer: when the unproven peers are at their cap, or the table is full, the oldest
/// unproven one goes. `false` when the table is full of proven peers (the newcomer is refused).
fn make_room(peers: &mut HashMap<SocketAddr, Peer>, gone: &mut Vec<SocketAddr>) -> bool {
    let unproven = peers
        .values()
        .filter(|p| !p.proven.load(Ordering::Relaxed))
        .count();
    if unproven < MAX_UNPROVEN && peers.len() < MAX_PEERS {
        return true;
    }
    let oldest = peers
        .iter()
        .filter(|(_, p)| !p.proven.load(Ordering::Relaxed))
        .min_by_key(|(_, p)| p.last)
        .map(|(a, _)| *a);
    match oldest {
        Some(a) => {
            if let Some(p) = peers.remove(&a) {
                forget(&p, gone);
            }
            true
        }
        None => peers.len() < MAX_PEERS,
    }
}

pub async fn server(port: u16, token: &str, kcp_local: SocketAddr) -> Res<ServerObfs> {
    let mask = Arc::new(Mask::new(token));
    let public = Arc::new(UdpSocket::bind(format!("0.0.0.0:{}", port)).await?);
    // For each real client we open a private loopback socket toward the KCP listener, so KCP sees
    // distinct peers.
    let peers: Arc<Mutex<HashMap<SocketAddr, Peer>>> = Arc::new(Mutex::new(HashMap::new()));
    let ports: Ports = Arc::new(Mutex::new(HashMap::new()));

    let (public1, mask1, peers1, ports1) =
        (public.clone(), mask.clone(), peers.clone(), ports.clone());
    let main_task = tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = match public1.recv_from(&mut buf).await {
                Ok(x) => x,
                Err(e) => {
                    if !super::dgram::transient(&e) {
                        eprintln!("kcp obfs: public socket: {}", e);
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    continue;
                }
            };
            // not ours (a scanner, a probe, noise): no peer, no socket, no answer
            let Some((s, e)) = mask1.open(&mut buf[..n]) else {
                continue;
            };
            let known = {
                let mut g = peers1.lock().unwrap_or_else(|e| e.into_inner());
                let r = g.get_mut(&from).map(|p| {
                    p.last = Instant::now();
                    (p.sock.clone(), p.lane_in.clone())
                });
                r
            };
            let (sock, lane_in) = match known {
                Some(x) => x,
                None => {
                    let mut gone = vec![];
                    let room = make_room(
                        &mut peers1.lock().unwrap_or_else(|e| e.into_inner()),
                        &mut gone,
                    );
                    drop_ports(&ports1, gone);
                    if !room {
                        continue;
                    }
                    let sock = match UdpSocket::bind("127.0.0.1:0").await {
                        Ok(s) => s,
                        Err(e) => {
                            eprintln!("kcp obfs: a loopback socket for a client: {}", e);
                            continue;
                        }
                    };
                    if let Err(e) = sock.connect(kcp_local).await {
                        eprintln!("kcp obfs: connecting to the KCP listener: {}", e);
                        continue;
                    }
                    let local = match sock.local_addr() {
                        Ok(a) => a,
                        Err(e) => {
                            eprintln!("kcp obfs: a loopback socket for a client: {}", e);
                            continue;
                        }
                    };
                    let sock = Arc::new(sock);
                    let (port, lane) = super::dgram::Port::pair_twice(super::dgram::MAX_WIRE);
                    ports1
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(local, port);
                    let proven = Arc::new(AtomicBool::new(false));
                    let pump = tokio::spawn(pump(
                        sock.clone(),
                        public1.clone(),
                        mask1.clone(),
                        from,
                        lane.out,
                        proven.clone(),
                    ));
                    peers1.lock().unwrap_or_else(|e| e.into_inner()).insert(
                        from,
                        Peer {
                            sock: sock.clone(),
                            last: Instant::now(),
                            proven,
                            pump,
                            lane_in: lane.inbox.clone(),
                        },
                    );
                    (sock, lane.inbox)
                }
            };
            super::dgram::deliver("kcp obfs", buf[s..e].to_vec(), &lane_in, &sock, None).await;
        }
    });

    // forget clients that went quiet (and clients whose pump died)
    let (peers2, ports2) = (peers.clone(), ports.clone());
    let reaper = tokio::spawn(async move {
        loop {
            tokio::time::sleep(REAP_EVERY).await;
            let gone = reap(
                &mut peers2.lock().unwrap_or_else(|e| e.into_inner()),
                Instant::now(),
            );
            drop_ports(&ports2, gone);
        }
    });

    Ok(ServerObfs {
        tasks: vec![main_task, reaper],
        peers,
        ports,
    })
}

fn drop_ports(ports: &Ports, gone: Vec<SocketAddr>) {
    if gone.is_empty() {
        return;
    }
    let mut pm = ports.lock().unwrap_or_else(|e| e.into_inner());
    for a in gone {
        pm.remove(&a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn peer(proven: bool, age: Duration) -> Peer {
        let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.expect("bind"));
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        Peer {
            sock,
            last: Instant::now() - age,
            proven: Arc::new(AtomicBool::new(proven)),
            pump: tokio::spawn(std::future::pending::<()>()),
            lane_in: tx,
        }
    }

    /// 3.85: replays from spoofed addresses (peers KCP never answers) cannot fill the table: they go
    /// quickly, the oldest makes room, and real clients are never pushed out by them
    #[tokio::test]
    async fn unanswered_peers_are_few_and_short_lived() {
        let mut peers = HashMap::new();
        let addr = |i: usize| -> SocketAddr {
            format!("10.0.{}.{}:4000", i / 250, i % 250 + 1)
                .parse()
                .expect("addr")
        };
        for i in 0..10 {
            peers.insert(addr(i), peer(true, Duration::from_secs(1)).await);
        }
        for i in 10..10 + MAX_UNPROVEN {
            let mut gone = vec![];
            assert!(make_room(&mut peers, &mut gone));
            assert!(gone.is_empty());
            peers.insert(
                addr(i),
                peer(false, Duration::from_millis((MAX_UNPROVEN + 10 - i) as u64)).await,
            );
        }
        // the cap is reached: the next newcomer pushes out the oldest unproven, never a real client
        let mut gone = vec![];
        assert!(make_room(&mut peers, &mut gone));
        assert_eq!(gone.len(), 1);
        assert!(
            !peers.contains_key(&addr(10)),
            "the oldest unproven peer went"
        );
        assert!((0..10).all(|i| peers.contains_key(&addr(i))));

        // after UNPROVEN_IDLE every unanswered peer is gone; answered ones stay until PEER_IDLE
        let gone = reap(&mut peers, Instant::now() + UNPROVEN_IDLE);
        assert_eq!(gone.len(), MAX_UNPROVEN - 1);
        assert_eq!(peers.len(), 10);
        let gone = reap(&mut peers, Instant::now() + PEER_IDLE);
        assert_eq!(gone.len(), 10);
        assert!(peers.is_empty());
    }

    /// a table full of real clients refuses a newcomer instead of pushing one of them out
    #[tokio::test]
    async fn a_table_full_of_real_clients_refuses_newcomers() {
        let mut peers = HashMap::new();
        for i in 0..MAX_PEERS {
            let a: SocketAddr = format!("10.1.{}.{}:4000", i / 250, i % 250 + 1)
                .parse()
                .expect("addr");
            peers.insert(a, peer(true, Duration::ZERO).await);
        }
        let mut gone = vec![];
        assert!(!make_room(&mut peers, &mut gone));
        assert!(gone.is_empty() && peers.len() == MAX_PEERS);
    }
}
