//! Kanki Tunnel mux: many user connections (TCP streams and UDP flows) over one encrypted link.
//!
//! Frame = [type u8][id u32 BE][payload]. Only the entry opens streams. Every stream has its own
//! flow-control window, so a slow user never blocks the others. UDP packets carry their target,
//! so the exit needs no extra setup message. PING/PONG measure the round trip and find dead links.

use super::link::{Rx, Tx};
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{mpsc, watch, Semaphore};

const OPEN: u8 = 1;
const DATA: u8 = 2;
const FIN: u8 = 3;
const WIN: u8 = 4;
const RST: u8 = 5;
const UDP: u8 = 6;
const PING: u8 = 8;
const PONG: u8 = 9;
/// "I have the datagram lane" (`dgram.rs`): the entry says it, the exit answers it; an end that
/// does not know the frame ignores it and the link stays stream-only
const DGOK: u8 = 10;
/// bytes one stream may have in flight before the other side says it has written them
const WINDOW: usize = 512 * 1024;
const CHUNK: usize = 16 * 1024;

/// Milliseconds on a monotonic clock of this process (3.85: it was the wall clock, and a clock step killed every
/// link as silent or kept a dead one). Starts far from 0, so "0 = never" still reads as long ago.
pub fn now_ms() -> u64 {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    EPOCH
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
        + (1 << 32)
}

/// The wall clock in ms (a time shown to people)
fn wall_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Streams one link carries at most (3.85: an exit took any number of OPENs)
const MAX_SLOTS: usize = 4096;
/// Bytes a stream may have waiting to be written to its socket: the window and one frame of slack. A peer that
/// sends past the window it was given is cut off (the queue had no bound)
const MAX_QUEUED: usize = WINDOW + 2 * CHUNK;
/// Packets waiting for one exit UDP flow's socket
const FLOW_QUEUE: usize = 256;

fn frame(t: u8, id: u32, payload: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(5 + payload.len());
    f.push(t);
    f.extend_from_slice(&id.to_be_bytes());
    f.extend_from_slice(payload);
    f
}

/// (the listening socket, the user's address, last use in ms)
pub type UdpBack = (Arc<UdpSocket>, SocketAddr, u64);

/// Counters shared by every link of one tunnel side.
#[derive(Default)]
pub struct Shared {
    pub rx_bytes: AtomicU64,
    pub tx_bytes: AtomicU64,
    pub streams: AtomicU64,
    /// entry: UDP flow id -> (the listening socket, the user's address)
    pub udp_back: Mutex<HashMap<u32, UdpBack>>,
    /// exit: the only "host:port" targets the entry may ask for (empty = none: a smart-test tunnel forwards
    /// nothing, it only reaches the test services inside the exit)
    pub allowed: Mutex<HashSet<String>>,
}

impl Shared {
    fn may_dial(&self, target: &str) -> bool {
        let a = self.allowed.lock().unwrap_or_else(|e| e.into_inner());
        a.contains(target)
    }
}

struct Slot {
    data: Option<mpsc::UnboundedSender<Vec<u8>>>,
    credit: Arc<Semaphore>,
    /// bytes delivered and not yet written out (`MAX_QUEUED`)
    queued: Arc<AtomicUsize>,
}

pub struct Session {
    out: mpsc::Sender<Vec<u8>>,
    slots: Mutex<HashMap<u32, Slot>>,
    next_id: AtomicU32,
    entry: bool,
    pub shared: Arc<Shared>,
    pub rtt_ms: AtomicU64,
    last_rx: AtomicU64,
    alive: AtomicBool,
    dead_tx: watch::Sender<bool>,
    /// when the writer last put a frame on the link (ms)
    last_tx: AtomicU64,
    /// exit: UDP flow id -> socket that talks to the target
    udp_out: Mutex<HashMap<u32, ExitFlow>>,
    pub since: u64,
    /// the `game` transport's datagram lane (`dgram.rs`), when this link has one
    lane: Mutex<Option<Arc<super::dgram::Lane>>>,
}

impl Session {
    /// Starts the reader, writer and keepalive tasks of a link and returns the session; with the
    /// `game` transport's datagram lane (`dgram.rs`) when it has one. The lane is in place before
    /// the reader runs, so the other end's `DGOK` can never arrive too early. The entry offers it;
    /// UDP uses it once the exit answered (an old exit never does, and nothing changes for it).
    pub fn start_with(
        tx: Tx,
        rx: Rx,
        entry: bool,
        shared: Arc<Shared>,
        lane: Option<super::dgram::Lane>,
    ) -> Arc<Session> {
        let lane = lane.map(Arc::new);
        let inbox = lane.as_ref().and_then(|l| l.port().take_inbox());
        let lane = if inbox.is_some() { lane } else { None };
        let (out, out_rx) = mpsc::channel::<Vec<u8>>(1024);
        let (dead_tx, _) = watch::channel(false);
        let s = Arc::new(Session {
            out,
            slots: Mutex::new(HashMap::new()),
            next_id: AtomicU32::new(1),
            entry,
            shared,
            rtt_ms: AtomicU64::new(0),
            last_rx: AtomicU64::new(now_ms()),
            alive: AtomicBool::new(true),
            dead_tx,
            last_tx: AtomicU64::new(now_ms()),
            udp_out: Mutex::new(HashMap::new()),
            since: wall_ms(),
            lane: Mutex::new(lane.clone()),
        });
        tokio::spawn(writer(s.clone(), tx, out_rx));
        tokio::spawn(reader(s.clone(), rx));
        tokio::spawn(keepalive(s.clone()));
        if let (Some(l), Some(inbox)) = (lane, inbox) {
            tokio::spawn(lane_reader(s.clone(), l, inbox));
            if entry && !s.control(frame(DGOK, 0, &[])) {
                eprintln!("tunnel link: the datagram lane offer could not be queued");
            }
        }
        s
    }

    /// An echo of the smart test: the lane when there is one, else the queue if it has room (never waits)
    fn echo(&self, f: Vec<u8>) {
        let lane = self.lane.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if lane.is_some_and(|l| l.send(&f)) {
            return;
        }
        self.control(f);
    }

    /// Whether UDP goes on the datagram lane right now
    pub fn lane_on(&self) -> bool {
        self.lane
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|l| l.on.load(Ordering::Relaxed))
            .unwrap_or(false)
    }

    /// A UDP frame: on the datagram lane when there is one (never waits behind the stream), else
    /// (or when it is too big for one datagram) on the stream
    async fn send_udp_frame(&self, f: Vec<u8>) -> bool {
        let lane = self.lane.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(l) = lane {
            // (last_tx is the stream writer's: the watchdog in `send` must still see a stuck stream)
            if l.send(&f) {
                return true;
            }
        }
        self.send(f).await
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }

    /// Waits until the link is gone.
    pub async fn closed(&self) {
        let mut w = self.dead_tx.subscribe();
        loop {
            if *w.borrow() || !self.is_alive() {
                return;
            }
            if w.changed().await.is_err() {
                return;
            }
        }
    }

    pub fn kill(&self) {
        if self.alive.swap(false, Ordering::Relaxed) {
            self.dead_tx.send_replace(true);
            let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            for (_, s) in slots.drain() {
                s.credit.close();
            }
            self.udp_out
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
        }
    }

    /// 3.85: a small answer of the reader (PONG, DGOK, an echo): queued at once or not at all. The reader never
    /// waits for room (a full queue stopped it, and with it the WIN frames that would have emptied the queue)
    fn control(&self, f: Vec<u8>) -> bool {
        self.is_alive() && self.out.try_send(f).is_ok()
    }

    async fn send(&self, f: Vec<u8>) -> bool {
        if !self.is_alive() {
            return false;
        }
        // a stuck writer (dead socket that has not errored yet) fills the bounded queue and
        // every sender would wait forever; instead of wedging until the watchdog fires, treat a
        // writer that wrote nothing for 5 s as a dead link and kill it so the tunnel reconnects
        // at once. A sender that only waits its turn behind a busy (but moving) writer keeps
        // waiting.
        loop {
            match tokio::time::timeout(Duration::from_secs(5), self.out.reserve()).await {
                Ok(Ok(permit)) => {
                    permit.send(f);
                    return true;
                }
                Ok(Err(_)) => return false,
                Err(_) => {
                    if !self.is_alive() {
                        return false;
                    }
                    if now_ms().saturating_sub(self.last_tx.load(Ordering::Relaxed)) > 5_000 {
                        self.kill();
                        return false;
                    }
                }
            }
        }
    }

    /// A new stream `id`; None when the id is taken or the link carries `MAX_SLOTS` streams already
    fn add_slot(
        &self,
        id: u32,
    ) -> Option<(
        mpsc::UnboundedReceiver<Vec<u8>>,
        Arc<Semaphore>,
        Arc<AtomicUsize>,
    )> {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        if slots.len() >= MAX_SLOTS || slots.contains_key(&id) {
            return None;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let credit = Arc::new(Semaphore::new(WINDOW));
        let queued = Arc::new(AtomicUsize::new(0));
        slots.insert(
            id,
            Slot {
                data: Some(tx),
                credit: credit.clone(),
                queued: queued.clone(),
            },
        );
        Some((rx, credit, queued))
    }

    fn remove(&self, id: u32) {
        if let Some(s) = self
            .slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id)
        {
            s.credit.close();
        }
    }

    /// entry: carries a user's TCP connection to `target` (dialed on the exit)
    pub async fn open_tcp(self: &Arc<Self>, user: TcpStream, target: &str) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let Some((rx, credit, queued)) = self.add_slot(id) else {
            return;
        };
        if !self.send(frame(OPEN, id, target.as_bytes())).await {
            self.remove(id);
            return;
        }
        pipe(self.clone(), id, user, rx, credit, queued).await;
    }

    /// entry: one UDP packet of flow `id` to `target`
    /// 3.85: a target longer than 255 bytes (its length is one byte) or a frame bigger than one record is not sent:
    /// the packet is lost, the link stays (it wrapped the length and broke every frame after it)
    pub async fn send_udp(&self, id: u32, target: &str, data: &[u8]) -> bool {
        let t = target.as_bytes();
        if t.len() > 255 || 5 + 1 + t.len() + data.len() > super::link::MAX_RECORD {
            return true;
        }
        let mut p = Vec::with_capacity(1 + t.len() + data.len());
        p.push(t.len() as u8);
        p.extend_from_slice(t);
        p.extend_from_slice(data);
        self.shared
            .tx_bytes
            .fetch_add(data.len() as u64, Ordering::Relaxed);
        self.send_udp_frame(frame(UDP, id, &p)).await
    }

    /// Data for stream `id`. False when the peer sent past its window: that stream is reset
    fn deliver(&self, id: u32, data: Vec<u8>) -> bool {
        let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let Some(slot) = slots.get(&id) else {
            return true;
        };
        let Some(tx) = slot.data.as_ref() else {
            return true;
        };
        let n = data.len();
        if slot.queued.fetch_add(n, Ordering::Relaxed) + n > MAX_QUEUED {
            drop(slots);
            self.rst(id);
            return false;
        }
        // the stream's writer is gone: what is left for it is not written anywhere
        if tx.send(data).is_err() {
            slot.queued.fetch_sub(n, Ordering::Relaxed);
        }
        true
    }

    fn fin(&self, id: u32) {
        if let Some(s) = self
            .slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&id)
        {
            s.data = None;
        }
    }

    fn rst(&self, id: u32) {
        if let Some(s) = self
            .slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&id)
        {
            s.data = None;
            s.credit.close();
        }
    }

    fn window(&self, id: u32, n: usize) {
        if let Some(s) = self
            .slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
        {
            s.credit.add_permits(n);
        }
    }
}

async fn writer(s: Arc<Session>, mut tx: Tx, mut out_rx: mpsc::Receiver<Vec<u8>>) {
    let mut dead = s.dead_tx.subscribe();
    loop {
        tokio::select! {
            f = out_rx.recv() => {
                let Some(f) = f else { break };
                if tx.send(&f).await.is_err() {
                    break;
                }
                s.last_tx.store(now_ms(), Ordering::Relaxed);
            }
            _ = dead.changed() => break,
        }
    }
    s.kill();
    tx.close().await;
}

async fn reader(s: Arc<Session>, mut rx: Rx) {
    let mut dead = s.dead_tx.subscribe();
    loop {
        let r = tokio::select! {
            r = rx.recv() => r,
            _ = dead.changed() => break,
        };
        let Ok(f) = r else { break };
        if f.len() < 5 {
            break;
        }
        s.last_rx.store(now_ms(), Ordering::Relaxed);
        handle(&s, &f).await;
    }
    s.kill();
}

/// The datagram lane's reader: only UDP frames come this way (and the lane must be agreed)
async fn lane_reader(
    s: Arc<Session>,
    lane: Arc<super::dgram::Lane>,
    mut inbox: mpsc::Receiver<Vec<u8>>,
) {
    let mut dead = s.dead_tx.subscribe();
    loop {
        let w = tokio::select! {
            w = inbox.recv() => w,
            _ = dead.changed() => break,
        };
        let Some(w) = w else { break };
        let Some(f) = lane.open(&w) else { continue };
        if f.len() < 5 || f[0] != UDP {
            continue;
        }
        s.last_rx.store(now_ms(), Ordering::Relaxed);
        handle(&s, &f).await;
    }
}

/// One frame from the other end (stream or datagram lane)
async fn handle(s: &Arc<Session>, f: &[u8]) {
    let t = f[0];
    let id = u32::from_be_bytes([f[1], f[2], f[3], f[4]]);
    let p = &f[5..];
    match t {
        DATA => {
            s.shared
                .rx_bytes
                .fetch_add(p.len() as u64, Ordering::Relaxed);
            if !s.deliver(id, p.to_vec()) && !s.control(frame(RST, id, &[])) {
                eprintln!(
                    "tunnel link: stream {} sent past its window and was cut",
                    id
                );
            }
        }
        WIN if p.len() == 4 => s.window(id, u32::from_be_bytes([p[0], p[1], p[2], p[3]]) as usize),
        FIN => s.fin(id),
        RST => s.rst(id),
        OPEN if !s.entry => {
            let target = String::from_utf8_lossy(p).to_string();
            match s.add_slot(id) {
                Some((rx_d, credit, queued)) => {
                    tokio::spawn(exit_open(s.clone(), id, target, rx_d, credit, queued));
                }
                // an id in use is ignored (the stream that has it goes on); too many streams: this one is refused
                None => {
                    let taken = s
                        .slots
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .contains_key(&id);
                    if !taken && !s.control(frame(RST, id, &[])) {
                        eprintln!("tunnel link: stream {} refused (too many), and the refusal could not be queued", id);
                    }
                }
            }
        }
        UDP => {
            if p.is_empty() {
                return;
            }
            let tl = p[0] as usize;
            if p.len() < 1 + tl {
                return;
            }
            let data = &p[1 + tl..];
            if s.entry {
                // a reply from the target: back to the user
                s.shared
                    .rx_bytes
                    .fetch_add(data.len() as u64, Ordering::Relaxed);
                let back = s
                    .shared
                    .udp_back
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&id)
                    .map(|(sock, addr, _)| (sock.clone(), *addr));
                // a socket that cannot take it now: a lost packet, as UDP is
                if let Some((sock, addr)) = back {
                    if let Err(e) = sock.try_send_to(data, addr) {
                        if e.kind() != std::io::ErrorKind::WouldBlock {
                            s.shared
                                .udp_back
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .remove(&id);
                        }
                    }
                }
            } else {
                let target = String::from_utf8_lossy(&p[1..1 + tl]).to_string();
                if target == super::probe::ECHO {
                    // smart-tunnel test: echo straight back through the tunnel (the same lane a
                    // game packet would take)
                    s.shared
                        .rx_bytes
                        .fetch_add(data.len() as u64, Ordering::Relaxed);
                    s.echo(frame(UDP, id, p));
                } else {
                    exit_udp(s, id, &target, data);
                }
            }
        }
        // the other end has the datagram lane too: use it (the exit answers once)
        DGOK => {
            let lane = s.lane.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(l) = lane {
                if !l.on.swap(true, Ordering::Relaxed)
                    && !s.entry
                    && !s.control(frame(DGOK, 0, &[]))
                {
                    eprintln!("tunnel link: the datagram lane answer could not be queued");
                }
            }
        }
        // a full queue: no PONG this time (the next PING is answered; a lost one only skips a sample)
        PING => {
            s.control(frame(PONG, 0, p));
        }
        PONG if p.len() == 8 => {
            let t0 = u64::from_be_bytes([p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]]);
            s.rtt_ms
                .store(now_ms().saturating_sub(t0), Ordering::Relaxed);
        }
        _ => {}
    }
}

async fn keepalive(s: Arc<Session>) {
    let mut dead = s.dead_tx.subscribe();
    loop {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(8)) => {}
            _ = dead.changed() => return,
        }
        if !s.is_alive() {
            return;
        }
        if now_ms().saturating_sub(s.last_rx.load(Ordering::Relaxed)) > 30_000 {
            // nothing came back for 30 s: the path is stalled, give the link up so a new one is made
            s.kill();
            return;
        }
        if !s.send(frame(PING, 0, &now_ms().to_be_bytes())).await {
            return;
        }
    }
}

/// exit: dials the target of a stream the entry opened
async fn exit_open(
    s: Arc<Session>,
    id: u32,
    target: String,
    rx: mpsc::UnboundedReceiver<Vec<u8>>,
    credit: Arc<Semaphore>,
    queued: Arc<AtomicUsize>,
) {
    // the smart-tunnel test service lives inside the exit itself
    let target = if target == super::probe::SPEED {
        super::probe::speed_addr().await.map(|a| a.to_string())
    } else if s.shared.may_dial(&target) {
        Some(target)
    } else {
        None
    };
    let tcp = match target {
        Some(t) => tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(t.as_str()))
            .await
            .ok()
            .and_then(|r| r.ok()),
        None => None,
    };
    match tcp {
        Some(tcp) => {
            // a socket without TCP_NODELAY still works, only with more delay on small writes
            if let Err(e) = tcp.set_nodelay(true) {
                eprintln!("tunnel stream {}: no TCP_NODELAY: {}", id, e);
            }
            pipe(s, id, tcp, rx, credit, queued).await;
        }
        None => {
            s.remove(id);
            // the link is going anyway when this cannot be sent
            s.send(frame(RST, id, &[])).await;
        }
    }
}

/// Most UDP out-sockets the exit keeps at once; past this, the idlest flows are evicted (like
/// the entry does) instead of letting a flood exhaust file descriptors
const MAX_EXIT_UDP: usize = 8192;
/// an exit flow socket is closed after this long without traffic (no reply ever / replied)
const EXIT_UDP_IDLE_NEW: u64 = 30_000;
const EXIT_UDP_IDLE: u64 = 180_000;

/// exit: one UDP flow: the packets waiting for its socket, when it was last used (ms) and its task
struct ExitFlow {
    tx: mpsc::Sender<Vec<u8>>,
    /// which opening of flow `id` this is (an evicted id may be opened again)
    gen: u64,
    last: u64,
    task: tokio::task::AbortHandle,
}

/// The keys of the oldest eighth of `entries` (by last use), so a full flow table is evicted in
/// a batch: one pass over the table per n/8 new flows instead of one per new flow.
pub(super) fn oldest_eighth<K: Copy>(entries: impl Iterator<Item = (K, u64)>) -> Vec<K> {
    let mut v: Vec<(K, u64)> = entries.collect();
    let n = (v.len() / 8).max(1).min(v.len());
    if n < v.len() {
        v.select_nth_unstable_by_key(n, |e| e.1);
    }
    v.truncate(n);
    v.into_iter().map(|e| e.0).collect()
}

/// exit: hands a UDP packet to its flow, starting the flow for a new id. 3.85: never waits: the socket is bound and
/// connected by the flow's own task (the reader waited for it, and every other stream with it)
fn exit_udp(s: &Arc<Session>, id: u32, target: &str, data: &[u8]) {
    s.shared
        .rx_bytes
        .fetch_add(data.len() as u64, Ordering::Relaxed);
    let mut out = s.udp_out.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(f) = out.get_mut(&id) {
        f.last = now_ms();
        // a full queue: a lost packet, as UDP is
        if let Err(mpsc::error::TrySendError::Closed(_)) = f.tx.try_send(data.to_vec()) {
            out.remove(&id);
        }
        return;
    }
    if !s.shared.may_dial(target) {
        return;
    }
    // one socket per flow: past the cap the least recently used flows are closed, so a
    // UDP flood can neither exhaust fds nor lock real flows out
    if out.len() >= MAX_EXIT_UDP {
        for old in oldest_eighth(out.iter().map(|(k, f)| (*k, f.last))) {
            if let Some(f) = out.remove(&old) {
                f.task.abort();
            }
        }
    }
    let (tx, rx) = mpsc::channel::<Vec<u8>>(FLOW_QUEUE);
    if tx.try_send(data.to_vec()).is_err() {
        return;
    }
    static GEN: AtomicU64 = AtomicU64::new(1);
    let gen = GEN.fetch_add(1, Ordering::Relaxed);
    let task = tokio::spawn(exit_flow(s.clone(), id, gen, target.to_string(), rx)).abort_handle();
    if let Some(f) = out.insert(
        id,
        ExitFlow {
            tx,
            gen,
            last: now_ms(),
            task,
        },
    ) {
        f.task.abort();
    }
}

/// exit: one UDP flow's socket: packets out from the queue, replies back through the link, until it is idle
async fn exit_flow(
    s: Arc<Session>,
    id: u32,
    gen: u64,
    target: String,
    mut rx: mpsc::Receiver<Vec<u8>>,
) {
    let bind = if target.starts_with('[') {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    };
    let sock = match tokio::time::timeout(Duration::from_secs(5), async {
        let sock = UdpSocket::bind(bind).await?;
        sock.connect(target.as_str()).await?;
        Ok::<_, std::io::Error>(sock)
    })
    .await
    {
        Ok(Ok(x)) => x,
        _ => {
            forget_flow(&s, id, gen);
            return;
        }
    };
    let mut buf = vec![0u8; 65536];
    let mut dead = s.dead_tx.subscribe();
    let mut replied = false;
    loop {
        tokio::select! {
            p = rx.recv() => {
                let Some(p) = p else { break };
                // a refused or full send (the target's port closed, a full buffer): a lost packet
                if let Err(e) = sock.send(&p).await {
                    if !matches!(e.kind(), std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::WouldBlock) && e.raw_os_error() != Some(105) {
                        break;
                    }
                }
            }
            r = tokio::time::timeout(Duration::from_secs(10), sock.recv(&mut buf)) => match r {
                Ok(Ok(n)) => {
                    replied = true;
                    if let Some(f) = s.udp_out.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&id) {
                        f.last = now_ms();
                    }
                    // a reply too big for one record cannot be framed: lost
                    if 5 + 1 + n > super::link::MAX_RECORD {
                        continue;
                    }
                    let mut p = Vec::with_capacity(1 + n);
                    p.push(0);
                    p.extend_from_slice(&buf[..n]);
                    s.shared.tx_bytes.fetch_add(n as u64, Ordering::Relaxed);
                    if !s.send_udp_frame(frame(UDP, id, &p)).await {
                        break;
                    }
                }
                // an ICMP "port unreachable" for an earlier packet: the flow goes on
                Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {}
                Ok(Err(_)) => break,
                // quiet for a while: close the flow once it has been idle too long (sooner if the
                // target never answered, as flood flows do)
                Err(_) => {
                    let last = s.udp_out.lock().unwrap_or_else(|e| e.into_inner()).get(&id).map(|f| f.last).unwrap_or(0);
                    let limit = if replied { EXIT_UDP_IDLE } else { EXIT_UDP_IDLE_NEW };
                    if now_ms().saturating_sub(last) > limit {
                        break;
                    }
                }
            },
            _ = dead.changed() => break,
        }
    }
    forget_flow(&s, id, gen);
}

/// Takes the flow out of the table, only when it is still this one (it may have been evicted and opened again)
fn forget_flow(s: &Session, id: u32, gen: u64) {
    let mut out = s.udp_out.lock().unwrap_or_else(|e| e.into_inner());
    if out.get(&id).is_some_and(|f| f.gen == gen) {
        out.remove(&id);
    }
}

/// Copies one TCP connection both ways through the mux, with flow control.
/// TCP keepalive on a user's (or a target's) connection: a phone that vanished without closing (a
/// mobile network that dropped it, a NAT that forgot it) is found within a few minutes, so its stream,
/// task and socket go instead of waiting forever on a read that never comes
fn keepalive_on(tcp: &TcpStream) {
    let ka = socket2::TcpKeepalive::new()
        .with_time(Duration::from_secs(120))
        .with_interval(Duration::from_secs(20))
        .with_retries(4);
    if let Err(e) = socket2::SockRef::from(tcp).set_tcp_keepalive(&ka) {
        eprintln!("tunnel stream: no TCP keepalive: {}", e);
    }
}

async fn pipe(
    s: Arc<Session>,
    id: u32,
    tcp: TcpStream,
    mut rx: mpsc::UnboundedReceiver<Vec<u8>>,
    credit: Arc<Semaphore>,
    queued: Arc<AtomicUsize>,
) {
    if !s.is_alive() {
        s.remove(id);
        return;
    }
    keepalive_on(&tcp);
    s.shared.streams.fetch_add(1, Ordering::Relaxed);
    let (mut r, mut w) = tcp.into_split();
    let s1 = s.clone();
    let up = async move {
        let mut buf = vec![0u8; CHUNK];
        let mut dead = s1.dead_tx.subscribe();
        loop {
            let n = tokio::select! {
                res = r.read(&mut buf) => match res { Ok(0) | Err(_) => break, Ok(n) => n },
                _ = dead.changed() => break,
            };
            match credit.acquire_many(n as u32).await {
                Ok(p) => p.forget(),
                Err(_) => break,
            }
            s1.shared.tx_bytes.fetch_add(n as u64, Ordering::Relaxed);
            if !s1.send(frame(DATA, id, &buf[..n])).await {
                break;
            }
        }
        // (a link that is gone takes the stream with it: nothing to tell)
        s1.send(frame(FIN, id, &[])).await;
    };
    let s2 = s.clone();
    let down = async move {
        let mut dead = s2.dead_tx.subscribe();
        while let Some(d) = rx.recv().await {
            let n = d.len();
            // 3.85: a user that stopped reading no longer holds the stream once the link is gone
            let wrote = tokio::select! {
                r = w.write_all(&d) => r.is_ok(),
                _ = dead.changed() => false,
            };
            queued.fetch_sub(n, Ordering::Relaxed);
            if !wrote {
                // the user is gone: this end stops taking data for it (3.85: it went on queueing what the other
                // side still sent) and tells the other side to stop sending
                s2.rst(id);
                s2.send(frame(RST, id, &[])).await;
                break;
            }
            if !s2.send(frame(WIN, id, &(n as u32).to_be_bytes())).await {
                break;
            }
        }
        // the socket is closed with the task either way; a shutdown that fails has nothing left to tell
        if let Err(e) = w.shutdown().await {
            if e.kind() != std::io::ErrorKind::NotConnected {
                eprintln!("tunnel stream {}: {}", id, e);
            }
        }
    };
    tokio::join!(up, down);
    s.remove(id);
    s.shared.streams.fetch_sub(1, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A raw link: the exit side as a Session, the other end bare (it sends whatever frames the test wants)
    async fn exit_and_raw(allowed: &[&str]) -> (Arc<Session>, Tx, Rx) {
        let (a, b) = tokio::io::duplex(1 << 22);
        let (ra, rb) = (
            super::super::link::Raw::Stream(Box::new(a)),
            super::super::link::Raw::Stream(Box::new(b)),
        );
        let (x, y) = tokio::join!(
            super::super::link::handshake(ra, "tok", false, false),
            super::super::link::handshake(rb, "tok", true, false)
        );
        let (etx, erx, _) = x.expect("exit handshake");
        let (ctx, crx, _) = y.expect("entry handshake");
        let shared = Arc::new(Shared::default());
        shared
            .allowed
            .lock()
            .unwrap()
            .extend(allowed.iter().map(|x| x.to_string()));
        (Session::start_with(etx, erx, false, shared, None), ctx, crx)
    }

    /// the next frame of type `t` from the exit within `ms`
    async fn next_of(rx: &mut Rx, t: u8, ms: u64) -> Option<Vec<u8>> {
        let end = tokio::time::Instant::now() + Duration::from_millis(ms);
        loop {
            let f = tokio::time::timeout_at(end, rx.recv()).await.ok()?.ok()?;
            if f[0] == t {
                return Some(f);
            }
        }
    }

    /// 3.85: a peer that ignores its window has that stream cut, the link and its other streams stay; an id in use
    /// is not opened again; no more than MAX_SLOTS streams
    #[tokio::test]
    async fn a_peer_past_its_window_is_cut_and_streams_are_bounded() {
        // a target that takes the connection and never reads
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = l.local_addr().unwrap().to_string();
        let hold = tokio::spawn(async move {
            let mut held = vec![];
            while let Ok((c, _)) = l.accept().await {
                held.push(c);
            }
        });
        let (s, mut tx, mut rx) = exit_and_raw(&[&target]).await;
        tx.send(&frame(OPEN, 1, target.as_bytes())).await.unwrap();
        tx.send(&frame(OPEN, 1, b"10.0.0.1:22")).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            s.slots.lock().unwrap().len(),
            1,
            "a second OPEN of id 1 is ignored"
        );
        // 16 MiB without waiting for a single WIN: far past the window and the socket buffers
        let chunk = vec![7u8; CHUNK];
        let mut cut = None;
        for _ in 0..1024 {
            if tx.send(&frame(DATA, 1, &chunk)).await.is_err() {
                break;
            }
            if let Ok(Ok(f)) = tokio::time::timeout(Duration::from_millis(1), rx.recv()).await {
                if f[0] == RST {
                    cut = Some(f);
                    break;
                }
            }
        }
        let cut = match cut {
            Some(f) => f,
            None => next_of(&mut rx, RST, 3000)
                .await
                .expect("the stream is reset"),
        };
        assert_eq!(u32::from_be_bytes([cut[1], cut[2], cut[3], cut[4]]), 1);
        assert!(s.is_alive(), "only the stream goes, not the link");
        // PING is still answered
        tx.send(&frame(PING, 0, &42u64.to_be_bytes()))
            .await
            .unwrap();
        assert!(next_of(&mut rx, PONG, 3000).await.is_some());
        // the stream table has a ceiling
        s.slots.lock().unwrap().clear();
        for id in 0..MAX_SLOTS as u32 {
            assert!(s.add_slot(10_000 + id).is_some());
        }
        assert!(s.add_slot(99).is_none());
        hold.abort();
    }

    /// 3.85: a UDP packet that cannot be framed (a target over 255 bytes, a frame over one record) is dropped and
    /// the link goes on
    #[tokio::test]
    async fn an_unframable_udp_packet_is_dropped_not_the_link() {
        let (a, b) = tokio::io::duplex(1 << 20);
        let (ra, rb) = (
            super::super::link::Raw::Stream(Box::new(a)),
            super::super::link::Raw::Stream(Box::new(b)),
        );
        let (x, y) = tokio::join!(
            super::super::link::handshake(ra, "tok", true, false),
            super::super::link::handshake(rb, "tok", false, false)
        );
        let (etx, erx, _) = x.unwrap();
        let (_xtx, mut xrx, _) = y.unwrap();
        let entry = Session::start_with(etx, erx, true, Arc::new(Shared::default()), None);
        let long = "a".repeat(300);
        assert!(entry.send_udp(1, &long, b"x").await);
        assert!(
            entry
                .send_udp(
                    2,
                    "127.0.0.1:53",
                    &vec![0u8; super::super::link::MAX_RECORD]
                )
                .await
        );
        assert!(entry.send_udp(3, "127.0.0.1:53", b"fits").await);
        let f = next_of(&mut xrx, UDP, 2000)
            .await
            .expect("the packet that fits arrives");
        assert_eq!(
            u32::from_be_bytes([f[1], f[2], f[3], f[4]]),
            3,
            "the ones that do not fit never went"
        );
        assert!(entry.is_alive());
    }

    /// the monotonic clock never goes back and starts far from 0
    #[test]
    fn mux_time_is_monotonic() {
        let a = now_ms();
        let b = now_ms();
        assert!(b >= a && a >= 1 << 32);
        assert!(wall_ms() > 1_600_000_000_000);
    }

    /// An exit with nothing to forward (a smart test) dials nothing the entry names, loopback least of all
    #[test]
    fn an_exit_dials_only_what_it_forwards() {
        let s = super::Shared::default();
        assert!(!s.may_dial("127.0.0.1:8080") && !s.may_dial("10.0.0.1:22"));
        s.allowed.lock().unwrap().insert("127.0.0.1:51820".into());
        assert!(s.may_dial("127.0.0.1:51820") && !s.may_dial("127.0.0.1:8080"));
    }

    #[test]
    fn evicts_the_oldest_eighth() {
        // keys 0..800, last use = key reversed, so the oldest are the highest keys
        let mut got = oldest_eighth((0u32..800).map(|k| (k, 1000 - k as u64)));
        got.sort();
        assert_eq!(got, (700..800).collect::<Vec<_>>());
        assert_eq!(
            oldest_eighth([(7u32, 5)].into_iter()),
            vec![7],
            "a tiny table still frees one"
        );
        assert!(oldest_eighth(std::iter::empty::<(u32, u64)>()).is_empty());
    }
}
