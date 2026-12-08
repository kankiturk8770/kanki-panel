//! Kanki Tunnel engine: runs the tunnels this server is part of.
//!
//! entry = the server users connect to (for example in Iran); exit = the server that reaches the
//! targets (for example the VPN server abroad). In `reverse` mode the exit dials the entry, in
//! `direct` mode the entry dials the exit. Links reconnect by themselves; a stalled link is
//! dropped after 30 s and a new one is made.

use super::link::{self, Res};
use super::mux::{now_ms, Session, Shared};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::{TcpListener, UdpSocket};
use tokio::task::JoinHandle;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Spec {
    pub id: String,
    pub name: String,
    /// "entry" | "exit"
    pub role: String,
    /// "reverse" (exit dials entry) | "direct" (entry dials exit)
    pub mode: String,
    /// "tcp" | "tcpmux" | "ws" | "wss" | "quic" | "kcp" | "cdn" | "hq" | "h2" | "dual" |
    /// "game" | "faketcp"
    /// (`hq`: QUIC under a masking layer, nothing on the wire looks like QUIC. `h2`: WebSocket over
    /// HTTP/2 over TLS 1.3 with browser-like ALPN and settings, many links share one TCP connection.
    /// `dual`: `hq` first, `h2` when UDP does not get through; the listener serves both on one port
    /// number. `hq`, `h2` and `dual` also pad every record to hide its real size.)
    /// (`cdn`: for whitelist-only networks. The dialer reaches the origin through a CDN edge over
    /// TLS + WebSocket; the origin listens on plain WebSocket. Works in both modes: `direct` = the
    /// CDN is in front of the exit, `reverse` = the CDN is in front of the entry.)
    /// (`game`: KCP at its fastest setting under the UDP mask, with Reed-Solomon FEC and optional
    /// packet duplication — built for gaming: a lost packet is rebuilt on the spot instead of
    /// waiting for a resend. `faketcp`: KCP over fake TCP packets (udp2raw style), for networks
    /// that throttle or cut UDP; on the wire there is only a TCP session.)
    pub transport: String,
    /// tunnel port on the listening side
    pub port: u16,
    /// dialing side: "host:port" of the listening side. For `cdn` it may list several edge
    /// addresses separated by commas; a failed link moves on to the next one.
    pub remote: String,
    pub token: String,
    /// parallel links (tcpmux / ws / wss)
    pub conns: u32,
    /// SNI spoof: the server name written in the TLS hello (wss / quic / cdn). It may list several
    /// names, comma separated: every link starts on a different one and a failed link moves on.
    /// (`ws` has no TLS: there this is only the HTTP Host header when `host` is empty.)
    pub sni: String,
    /// HTTP Host header of the WebSocket request (ws / wss / cdn); empty = same as the SNI
    pub host: String,
    pub path: String,
    /// wss / cdn: send the TLS ClientHello in tiny TCP segments (defeats SNI filters that do not reassemble)
    pub frag: bool,
    /// forwarded ports: "443" or "8443:443" (port on the entry : port on the exit)
    pub tcp: Vec<String>,
    pub udp: Vec<String>,
    /// exit: the host the forwarded ports are reached on
    pub target: String,
    /// wss listener: certificate files (empty = self-signed)
    pub cert: String,
    pub key: String,
    /// smart-tunnel test: no user ports; the entry measures this transport once and reports it
    pub probe: bool,
    /// entry: address the forwarded ports listen on (empty = every address)
    pub bind: String,
    /// an AmneziaWG interface instead of a Kanki link (handled by `awg`, not by the engine)
    pub awg: Option<super::awg::AwgSpec>,
    /// a Hysteria2 link instead of a Kanki link (handled by `hy2t`, not by the engine)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hy2: Option<super::hy2t::Hy2Spec>,
    /// a direct tunnel in the kernel (iptables / GRE) instead of a Kanki link (handled by `kfwd`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fwd: Option<super::kfwd::FwdSpec>,
    /// KANKI-UP: udp2raw pairs (one per forwarded UDP port) instead of a Kanki link (handled by `kup`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kup: Option<Vec<super::kup::KupSpec>>,
    /// `game`: FEC "data:parity" ("8:3", "" = 8:3, "off" = no FEC, "auto" = Game-FEC Pro) and packet
    /// duplication
    pub fec: String,
    pub dup: bool,
    /// Game-FEC Pro: the core the tunnel carries ("wg" | ""), a label only
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub profile: String,
}

impl Spec {
    pub fn game_opts(&self) -> super::game::GameOpts {
        super::game::GameOpts::parse(&self.fec, self.dup)
    }
}

impl Spec {
    pub fn listens(&self) -> bool {
        (self.role == "entry" && self.mode != "direct")
            || (self.role == "exit" && self.mode == "direct")
    }
    /// records carry random padding (both ends decide this from the transport name)
    fn padded(&self) -> bool {
        matches!(self.transport.as_str(), "hq" | "h2" | "dual")
    }
    fn links(&self) -> u32 {
        match self.transport.as_str() {
            "tcp" => 1,
            _ => self.conns.clamp(1, 16),
        }
    }
    fn bind_host(&self) -> String {
        let b = self.bind.trim();
        if b.is_empty() {
            "0.0.0.0".into()
        } else {
            b.to_string()
        }
    }
    fn target_host(&self) -> String {
        let t = self.target.trim();
        if t.is_empty() {
            "127.0.0.1".into()
        } else {
            t.to_string()
        }
    }
}

/// "host:port", with an IPv6 address in brackets ("[::1]:443")
pub fn host_port(host: &str, port: u16) -> String {
    let h = host.trim();
    if h.contains(':') && !h.starts_with('[') {
        format!("[{}]:{}", h, port)
    } else {
        format!("{}:{}", h, port)
    }
}

/// "443" -> (443, 443); "8443:443" -> (8443, 443); "1000-1005" -> six pairs. 3.85: one pair per entry port, the
/// first one written ("8443:443, 8443:22" listened twice on 8443)
pub fn parse_ports(list: &[String]) -> Vec<(u16, u16)> {
    let mut out = vec![];
    for item in list {
        for part in item.split(',') {
            let p = part.trim();
            if p.is_empty() {
                continue;
            }
            if let Some((a, b)) = p.split_once(':') {
                if let (Ok(a), Ok(b)) = (a.trim().parse::<u16>(), b.trim().parse::<u16>()) {
                    if a > 0 && b > 0 {
                        out.push((a, b));
                    }
                }
            } else if let Some((a, b)) = p.split_once('-') {
                if let (Ok(a), Ok(b)) = (a.trim().parse::<u16>(), b.trim().parse::<u16>()) {
                    if a > 0 && a <= b && b - a < 512 {
                        for x in a..=b {
                            out.push((x, x));
                        }
                    }
                }
            } else if let Ok(a) = p.parse::<u16>() {
                if a > 0 {
                    out.push((a, a));
                }
            }
        }
    }
    let mut seen = HashSet::new();
    out.retain(|(a, _)| seen.insert(*a));
    out.sort();
    out
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Status {
    pub id: String,
    pub role: String,
    pub links: usize,
    pub want: usize,
    pub rtt_ms: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub streams: u64,
    pub udp_flows: usize,
    pub error: String,
    pub since: u64,
    pub transport: String,
    pub listening: bool,
    /// smart-tunnel test result (entry side of a probe)
    pub probe: Option<serde_json::Value>,
    /// live quality of the tunnel (entry side, once a minute): {at, n, loss, ping, jit, max}
    pub quality: Option<serde_json::Value>,
    /// links whose UDP takes the datagram lane (`game` transport, both ends updated)
    pub lanes: usize,
}

struct State {
    sessions: Mutex<Vec<Arc<Session>>>,
    /// 3.85: the tunnel was stopped: a link that finishes its handshake afterwards is closed at once, not kept
    /// (it lived on with nobody to use or close it)
    stopped: AtomicBool,
    shared: Arc<Shared>,
    error: Mutex<String>,
    rr: AtomicUsize,
    next_udp: AtomicU32,
    probe: Mutex<Option<serde_json::Value>>,
    quality: Mutex<Option<serde_json::Value>>,
    /// when the last user TCP connection / UDP packet came in (ms): the lanes below
    last_tcp: AtomicU64,
    last_udp: AtomicU64,
}

/// How long a lane split stays after the last TCP connection or UDP packet. Long, so the split does
/// not flap: every change moves a UDP flow to another link once, and the exit then sends it from a
/// new port (WireGuard, AmneziaWG and QUIC follow that by themselves, but once is enough).
const LANE_HOLD_MS: u64 = 10 * 60_000;

/// Which live link (index into `len` links) carries a connection. With two or more links and both
/// kinds of traffic going, UDP (games, WireGuard, AmneziaWG) gets the first half of the
/// links and TCP (Xray, downloads) the rest: a big TCP download then never sits in the same ordered
/// link as game packets, so a game packet never waits for a lost download packet to be sent again.
/// Otherwise each kind uses every link.
pub(crate) fn lane(len: usize, key: usize, udp: bool, split: bool) -> usize {
    if len < 2 || !split {
        return key % len.max(1);
    }
    let u = len.div_ceil(2);
    if udp {
        key % u
    } else {
        u + key % (len - u)
    }
}

impl State {
    fn set_err(&self, e: impl ToString) {
        *self.error.lock().unwrap_or_else(|e| e.into_inner()) = e.to_string();
    }
    fn add(&self, s: Arc<Session>) {
        let mut v = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        // checked under the same lock `stop` drains under: either it is drained, or it is never kept
        if self.stopped.load(Ordering::Acquire) {
            drop(v);
            s.kill();
            return;
        }
        v.push(s);
        drop(v);
        self.error.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
    fn drop_dead(&self) {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|s| s.is_alive());
    }
    fn pick(&self, key: usize) -> Option<Arc<Session>> {
        let v = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let alive: Vec<&Arc<Session>> = v.iter().filter(|s| s.is_alive()).collect();
        if alive.is_empty() {
            return None;
        }
        Some(alive[key % alive.len()].clone())
    }
    /// `pick` with the UDP / TCP lanes (see `lane`)
    fn pick_lane(&self, key: usize, udp: bool) -> Option<Arc<Session>> {
        let now = now_ms();
        let recent = |t: &AtomicU64| now.saturating_sub(t.load(Ordering::Relaxed)) < LANE_HOLD_MS;
        let split = if udp {
            self.shared.streams.load(Ordering::Relaxed) > 0 || recent(&self.last_tcp)
        } else {
            recent(&self.last_udp)
        };
        let v = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let alive: Vec<&Arc<Session>> = v.iter().filter(|s| s.is_alive()).collect();
        if alive.is_empty() {
            return None;
        }
        Some(alive[lane(alive.len(), key, udp, split)].clone())
    }
    async fn wait_pick(&self, key: usize) -> Option<Arc<Session>> {
        for _ in 0..40 {
            if let Some(s) = self.pick_lane(key, false) {
                return Some(s);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        None
    }
}

pub struct Running {
    pub spec: Spec,
    state: Arc<State>,
    tasks: Vec<JoinHandle<()>>,
}

impl Running {
    pub fn start(spec: Spec) -> Running {
        let shared = Arc::new(Shared::default());
        if spec.role == "exit" {
            // the exit only dials what this tunnel forwards
            let host = spec.target_host();
            let mut allow = HashSet::new();
            for (_, b) in parse_ports(&spec.tcp)
                .into_iter()
                .chain(parse_ports(&spec.udp))
            {
                allow.insert(host_port(&host, b));
            }
            *shared.allowed.lock().unwrap_or_else(|e| e.into_inner()) = allow;
        }
        let state = Arc::new(State {
            sessions: Mutex::new(vec![]),
            stopped: AtomicBool::new(false),
            shared,
            error: Mutex::new(String::new()),
            rr: AtomicUsize::new(0),
            next_udp: AtomicU32::new(1),
            probe: Mutex::new(None),
            quality: Mutex::new(None),
            last_tcp: AtomicU64::new(0),
            last_udp: AtomicU64::new(0),
        });
        let mut tasks = vec![];
        if spec.transport == "baseline" {
            // raw network ping, no tunnel: the entry pings the exit directly (ICMP). Fully isolated
            // from the link/mux engine; the exit side does nothing. Never carries user traffic.
            if spec.role == "entry" {
                tasks.push(tokio::spawn(baseline_task(
                    spec.remote.clone(),
                    state.clone(),
                )));
            }
            return Running { spec, state, tasks };
        }
        if spec.listens() {
            tasks.push(tokio::spawn(listen_loop(spec.clone(), state.clone())));
        } else {
            for i in 0..spec.links() {
                tasks.push(tokio::spawn(dial_loop(spec.clone(), state.clone(), i)));
            }
        }
        if spec.role == "entry" {
            let host = spec.target_host();
            for (a, b) in parse_ports(&spec.tcp) {
                tasks.push(tokio::spawn(user_tcp(
                    spec.bind_host(),
                    a,
                    host_port(&host, b),
                    state.clone(),
                )));
            }
            for (a, b) in parse_ports(&spec.udp) {
                tasks.push(tokio::spawn(user_udp(
                    spec.bind_host(),
                    a,
                    host_port(&host, b),
                    state.clone(),
                )));
            }
        }
        if spec.probe && spec.role == "entry" {
            tasks.push(tokio::spawn(probe_task(state.clone())));
        } else if spec.role == "entry" {
            tasks.push(tokio::spawn(quality_task(state.clone())));
        }
        Running { spec, state, tasks }
    }

    /// Stops the tunnel and waits until its tasks are gone (3.85: so a restart finds its ports free)
    pub async fn stop(self) {
        for t in &self.tasks {
            t.abort();
        }
        {
            let mut v = self
                .state
                .sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.state.stopped.store(true, Ordering::Release);
            for s in v.drain(..) {
                s.kill();
            }
        }
        self.state
            .shared
            .udp_back
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        for t in self.tasks {
            if let Err(e) = t.await {
                if !e.is_cancelled() {
                    eprintln!("tunnel {}: a task ended badly: {}", self.spec.id, e);
                }
            }
        }
    }

    /// One live quality measurement right now (the tests; the panel waits for `quality_task`)
    #[cfg(test)]
    pub async fn quality_now(&self) -> Option<serde_json::Value> {
        let s = self.state.pick(0)?;
        super::probe::udp_quality(&s, &self.state.shared, QUALITY_FLOW)
            .await
            .ok()
    }

    pub fn status(&self) -> Status {
        let v = self
            .state
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let alive: Vec<&Arc<Session>> = v.iter().filter(|s| s.is_alive()).collect();
        let rtts: Vec<u64> = alive
            .iter()
            .map(|s| s.rtt_ms.load(Ordering::Relaxed))
            .filter(|r| *r > 0)
            .collect();
        let sh = &self.state.shared;
        Status {
            id: self.spec.id.clone(),
            role: self.spec.role.clone(),
            links: alive.len(),
            want: self.spec.links() as usize,
            rtt_ms: if rtts.is_empty() {
                0
            } else {
                rtts.iter().sum::<u64>() / rtts.len() as u64
            },
            rx_bytes: sh.rx_bytes.load(Ordering::Relaxed),
            tx_bytes: sh.tx_bytes.load(Ordering::Relaxed),
            streams: sh.streams.load(Ordering::Relaxed),
            udp_flows: sh.udp_back.lock().unwrap_or_else(|e| e.into_inner()).len(),
            error: self
                .state
                .error
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            since: alive.iter().map(|s| s.since).min().unwrap_or(0) / 1000,
            transport: self.spec.transport.clone(),
            listening: self.spec.listens(),
            probe: self
                .state
                .probe
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            quality: self
                .state
                .quality
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            lanes: alive.iter().filter(|s| s.lane_on()).count(),
        }
    }
}

/// `hs_permit`: on the listening side, one of the limited places for handshakes in progress; it is
/// given back as soon as the handshake is over (a link that lives on does not hold it).
async fn run_link(
    spec: &Spec,
    state: &Arc<State>,
    raw: link::Raw,
    client: bool,
    hs_permit: Option<tokio::sync::OwnedSemaphorePermit>,
) -> Res<()> {
    let port = raw.port();
    let hs = link::handshake(raw, &spec.token, client, spec.padded()).await;
    drop(hs_permit);
    let (tx, rx, keys) = hs?;
    // the `game` transport's datagram lane: UDP that never waits behind the ordered stream
    let lane = port.map(|p| super::dgram::Lane::new(p, &keys));
    let s = Session::start_with(tx, rx, spec.role == "entry", state.shared.clone(), lane);
    state.add(s.clone());
    s.closed().await;
    state.drop_dead();
    Ok(())
}

async fn listen_loop(spec: Spec, state: Arc<State>) {
    let spec = Arc::new(spec);
    // at most this many token handshakes at the same time: a connection that got through TLS or
    // QUIC but then says nothing must not be able to pile up without limit
    let hs_slots = Arc::new(tokio::sync::Semaphore::new(256));
    // 3.85: a listener that fails is bound again (it was polled forever, every 200 ms)
    loop {
        accept_loop(&spec, &state, &hs_slots).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Binds the tunnel's port and takes links until accepting fails
async fn accept_loop(spec: &Arc<Spec>, state: &Arc<State>, hs_slots: &Arc<tokio::sync::Semaphore>) {
    let mut l = loop {
        match link::Listener::bind(
            &spec.transport,
            spec.port,
            &spec.cert,
            &spec.key,
            &spec.token,
            spec.game_opts(),
        )
        .await
        {
            Ok(l) => break l,
            Err(e) => {
                state.set_err(format!("cannot listen on port {}: {}", spec.port, e));
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
    };
    {
        let mut e = state.error.lock().unwrap_or_else(|e| e.into_inner());
        if e.starts_with("cannot listen") {
            e.clear();
        }
    }
    loop {
        let (raw, peer) = match l.accept().await {
            Ok(x) => x,
            Err(e) => {
                state.set_err(format!("port {}: {} (listening again)", spec.port, e));
                return;
            }
        };
        let Ok(permit) = hs_slots.clone().try_acquire_owned() else {
            drop(raw);
            continue;
        };
        let (spec, state) = (spec.clone(), state.clone());
        tokio::spawn(async move {
            if let Err(e) = run_link(&spec, &state, raw, false, Some(permit)).await {
                // wrong tokens from scanners are not worth showing; real failures are
                let m = e.to_string();
                if !m.contains("bad record")
                    && !m.contains("bad hello")
                    && !m.contains("handshake timeout")
                {
                    state.set_err(format!("{}: {}", peer, m));
                }
            }
        });
    }
}

/// "a, b;c d" -> ["a", "b", "c", "d"]
fn split_list(s: &str) -> Vec<String> {
    s.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .map(|x| x.trim())
        .filter(|x| !x.is_empty())
        .map(|x| x.to_string())
        .collect()
}

async fn dial_loop(spec: Spec, state: Arc<State>, n: u32) {
    // links start a little apart so they do not all hit the other side at once
    tokio::time::sleep(Duration::from_millis(150 * n as u64)).await;
    // several edge addresses (cdn) and TLS names (wss / quic / cdn): every link starts on a different
    // one, and a link that fails moves to the next combination. A link that worked keeps its address.
    let remotes = if spec.transport == "cdn" {
        split_list(&spec.remote)
    } else {
        vec![]
    };
    let snis = if matches!(
        spec.transport.as_str(),
        "cdn" | "wss" | "quic" | "hq" | "h2" | "dual"
    ) {
        split_list(&spec.sni)
    } else {
        vec![]
    };
    // the HTTP Host header may list several names too (cdn / wss / ws): a failed link tries the next
    let hosts = if matches!(spec.transport.as_str(), "cdn" | "wss" | "ws") {
        split_list(&spec.host)
    } else {
        vec![]
    };
    let mut attempt = n as usize;
    let mut wait = 1u64;
    loop {
        let t0 = now_ms();
        let remote = if remotes.is_empty() {
            spec.remote.clone()
        } else {
            remotes[attempt % remotes.len()].clone()
        };
        let sni = if snis.is_empty() {
            spec.sni.clone()
        } else {
            let step = attempt / remotes.len().max(1);
            snis[step % snis.len()].clone()
        };
        let host = if hosts.is_empty() {
            spec.host.clone()
        } else {
            hosts[(attempt / (remotes.len().max(1) * snis.len().max(1))) % hosts.len()].clone()
        };
        match link::dial(
            &spec.transport,
            &remote,
            &sni,
            &host,
            &spec.path,
            &spec.token,
            spec.frag,
            spec.game_opts(),
        )
        .await
        {
            Ok(raw) => match run_link(&spec, &state, raw, true, None).await {
                Ok(()) => {}
                Err(e) => state.set_err(e),
            },
            Err(e) => state.set_err(format!("{}: {}", remote, e)),
        }
        // a link that lived for a while resets the back-off and keeps its address
        if now_ms().saturating_sub(t0) > 20_000 {
            wait = 1;
        } else {
            attempt += 1;
        }
        tokio::time::sleep(Duration::from_secs(wait)).await;
        wait = (wait * 2).min(10);
    }
}

/// Most user TCP connections one port carries at the same time (3.85: a flood of connections waited for a link
/// with no limit, each a task and a socket)
const MAX_USER_TCP: usize = 4096;

async fn user_tcp(bind: String, port: u16, target: String, state: Arc<State>) {
    let addr = host_port(&bind, port);
    let l = loop {
        match TcpListener::bind(&addr).await {
            Ok(l) => break l,
            Err(e) => {
                state.set_err(format!("TCP port {} is busy: {}", port, e));
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    };
    let target = Arc::new(target);
    let slots = Arc::new(tokio::sync::Semaphore::new(MAX_USER_TCP));
    loop {
        // a free place first: past the limit, new connections wait in the kernel's backlog
        let Ok(slot) = slots.clone().acquire_owned().await else {
            return;
        };
        let Ok((user, _)) = l.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        if let Err(e) = user.set_nodelay(true) {
            // the connection is already gone
            state.set_err(format!("TCP port {}: {}", port, e));
            continue;
        }
        let (state, target) = (state.clone(), target.clone());
        tokio::spawn(async move {
            let _slot = slot;
            let key = state.rr.fetch_add(1, Ordering::Relaxed);
            state.last_tcp.store(now_ms(), Ordering::Relaxed);
            if let Some(s) = state.wait_pick(key).await {
                s.open_tcp(user, &target).await;
            }
        });
    }
}

/// Most UDP flows one user-facing port keeps at the same time; a flood past this evicts the
/// idlest flows instead of growing without bounds (see below)
const MAX_UDP_FLOWS: usize = 8192;

async fn user_udp(bind: String, port: u16, target: String, state: Arc<State>) {
    let addr = host_port(&bind, port);
    let sock = loop {
        match UdpSocket::bind(&addr).await {
            Ok(s) => break Arc::new(s),
            Err(e) => {
                state.set_err(format!("UDP port {} is busy: {}", port, e));
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    };
    let mut flows: HashMap<SocketAddr, (u32, u64)> = HashMap::new();
    let mut buf = vec![0u8; 65536];
    // 3.85: idle flows go once a minute even when nothing comes in (before, only the next packet cleaned up)
    let mut clean = tokio::time::interval(Duration::from_secs(60));
    clean.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut errors = 0u32;
    loop {
        let got = tokio::select! {
            r = sock.recv_from(&mut buf) => r,
            _ = clean.tick() => {
                let now = now_ms();
                let old: Vec<(SocketAddr, u32)> = flows.iter().filter(|(_, f)| now.saturating_sub(f.1) > 180_000).map(|(a, f)| (*a, f.0)).collect();
                let mut back = state.shared.udp_back.lock().unwrap_or_else(|e| e.into_inner());
                for (a, id) in old {
                    flows.remove(&a);
                    back.remove(&id);
                }
                continue;
            }
        };
        let (n, from) = match got {
            Ok(x) => {
                errors = 0;
                x
            }
            Err(e) => {
                // an ICMP error of an earlier send comes back here: wait a little longer each time, never spin
                errors = errors.saturating_add(1);
                if errors == 1 {
                    state.set_err(format!("UDP port {}: {}", port, e));
                }
                tokio::time::sleep(Duration::from_millis((10u64 << errors.min(6)).min(500))).await;
                continue;
            }
        };
        let now = now_ms();
        let id = match flows.get_mut(&from) {
            Some(f) => {
                f.1 = now;
                f.0
            }
            None => {
                // a UDP flood from many forged sources would otherwise open a flow (and on the
                // exit, a socket) per source until fds and memory run out: cap the table and
                // evict the idlest eighth when it is full (in a batch, so a flood does not cost
                // a scan of the whole table per packet)
                if flows.len() >= MAX_UDP_FLOWS {
                    let mut back = state
                        .shared
                        .udp_back
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    for a in super::mux::oldest_eighth(flows.iter().map(|(a, f)| (*a, f.1))) {
                        if let Some((fid, _)) = flows.remove(&a) {
                            back.remove(&fid);
                        }
                    }
                }
                let id = state.next_udp.fetch_add(1, Ordering::Relaxed);
                flows.insert(from, (id, now));
                id
            }
        };
        state
            .shared
            .udp_back
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, (sock.clone(), from, now));
        // one flow stays on one link, so its packets keep their order
        state.last_udp.store(now, Ordering::Relaxed);
        if let Some(s) = state.pick_lane(id as usize, true) {
            s.send_udp(id, &target, &buf[..n]).await;
        }
    }
}

/// One measurement per probe tunnel; probes on one server run one after another so they do not
/// share the bandwidth and spoil each other's numbers.
static PROBE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Raw base ping between the two servers: no tunnel at all, the entry ICMP-pings the exit host.
/// Shows the network's own latency so one can see how much each tunnel adds on top.
async fn baseline_task(remote: String, state: Arc<State>) {
    *state.probe.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(serde_json::json!({"done": false, "stage": "testing"}));
    let host = remote
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let r = match tokio::task::spawn_blocking(move || baseline_ping(&host)).await {
        Ok(v) => v,
        Err(e) => {
            serde_json::json!({"done": true, "failed": true, "baseline": true, "error": format!("baseline test failed: {}", e)})
        }
    };
    *state.probe.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
}

fn baseline_ping(host: &str) -> serde_json::Value {
    use serde_json::json;
    // host is an IP or domain; ping runs without a shell, but keep it to safe characters anyway (3.85: and never
    // an option: no leading '-', and `--` before it)
    if host.is_empty()
        || host.starts_with('-')
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".:-_".contains(c))
    {
        return json!({"done": true, "failed": true, "baseline": true, "error": "the exit server has no address set"});
    }
    let v6 = host.contains(':');
    let out = match std::process::Command::new("ping")
        .args(["-n", "-c", "6", "-w", "10", "--", host])
        .output()
    {
        Ok(o) => o,
        Err(_) => {
            return json!({"done": true, "failed": true, "baseline": true, "error": "ping is not installed on the entry server (apt install -y iputils-ping)"})
        }
    };
    let text = String::from_utf8_lossy(&out.stdout);
    match parse_ping(&text) {
        Some((ms, loss)) => {
            // the largest packet that passes the route whole (DF set): a tunnel that sends bigger ones is cut
            // where nothing tells it so, and then only small packets (ping, the handshake) get through
            let mtu = path_mtu(v6, |payload| {
                let n = payload.to_string();
                std::process::Command::new("ping")
                    .args([
                        "-n",
                        "-M",
                        "do",
                        "-s",
                        n.as_str(),
                        "-c",
                        "2",
                        "-w",
                        "3",
                        "--",
                        host,
                    ])
                    .output()
                    .map(|o| {
                        parse_ping(&String::from_utf8_lossy(&o.stdout))
                            .is_some_and(|(_, l)| l < 100.0)
                    })
                    .unwrap_or(false)
            });
            json!({"done": true, "baseline": true, "ping_ms": (ms * 10.0).round() / 10.0, "loss": loss, "path_mtu": mtu})
        }
        None => json!({"done": true, "failed": true, "baseline": true,
            "error": "the exit did not answer ICMP (ping may be blocked between the two servers)"}),
    }
}

/// The route's MTU (IP packet bytes) from ICMP payloads that pass with "don't fragment": 1500 when a full
/// packet passes, else the largest found between 576 and 1500 (8-byte steps), None when even 576 does not
/// pass. `fits(payload)` sends one probe; IP + ICMP headers are 28 bytes (48 on IPv6).
pub fn path_mtu(v6: bool, fits: impl Fn(u16) -> bool) -> Option<u16> {
    let hdr: u16 = if v6 { 48 } else { 28 };
    if fits(1500 - hdr) {
        return Some(1500);
    }
    let (mut lo, mut hi) = (576 - hdr, 1500 - hdr);
    if !fits(lo) {
        return None;
    }
    // lo passes, hi does not
    while hi - lo > 8 {
        let mid = lo + (hi - lo) / 2;
        if fits(mid) {
            lo = mid
        } else {
            hi = mid
        }
    }
    Some(lo + hdr)
}

/// (avg RTT ms, packet-loss %) from `ping` output, or None when nothing came back.
fn parse_ping(text: &str) -> Option<(f64, f64)> {
    // "rtt min/avg/max/mdev = 1.1/2.2/3.3/0.4 ms" -> the avg (second number)
    let avg = text
        .lines()
        .find(|l| l.contains("min/avg/max"))
        .and_then(|l| l.split('=').nth(1))
        .and_then(|s| s.trim().split('/').nth(1))
        .and_then(|s| s.trim().parse::<f64>().ok())?;
    // "6 packets transmitted, 6 received, 0% packet loss"
    let loss = text
        .lines()
        .find(|l| l.contains("packet loss"))
        .and_then(|l| l.split(',').find(|p| p.contains("packet loss")))
        .and_then(|p| p.trim().split('%').next())
        .and_then(|s| s.trim().parse::<f64>().ok())
        .unwrap_or(0.0);
    Some((avg, loss))
}

/// UDP flow id of the live quality check (the user flows count up from 1, the smart test uses 0x7FFF_FF00)
const QUALITY_FLOW: u32 = 0x7FFF_FE00;
/// how often the entry measures its tunnel
pub const QUALITY_EVERY: Duration = Duration::from_secs(60);

/// entry: once a minute, 20 small UDP packets through the tunnel to the exit's echo and back
/// (`probe::udp_quality`), so the panel sees loss, ping and jitter as a game would. A minute with no
/// link leaves no result (the tunnel's own up/down alert covers that).
async fn quality_task(state: Arc<State>) {
    // spread the tunnels of a server over the minute
    let first = 15 + rand::random::<u64>() % 45;
    tokio::time::sleep(Duration::from_secs(first)).await;
    loop {
        // measured on the UDP lane: the link the games use
        let r = match state.pick_lane(0, true) {
            Some(s) => tokio::time::timeout(
                Duration::from_secs(5),
                super::probe::udp_quality(&s, &state.shared, QUALITY_FLOW),
            )
            .await
            .ok()
            .and_then(|r| r.ok())
            .map(|mut v| {
                v["at"] = serde_json::json!(crate::util::now());
                v
            }),
            None => None,
        };
        *state.quality.lock().unwrap_or_else(|e| e.into_inner()) = r;
        tokio::time::sleep(QUALITY_EVERY).await;
    }
}

async fn probe_task(state: Arc<State>) {
    *state.probe.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(serde_json::json!({"done": false, "stage": "connecting"}));
    // wait up to 20 s for the first link (the agents fetch their list every 5 s)
    let mut sess = None;
    for _ in 0..100 {
        if let Some(s) = state.pick(0) {
            sess = Some(s);
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let Some(s) = sess else {
        let e = state
            .error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        *state.probe.lock().unwrap_or_else(|e| e.into_inner()) = Some(
            serde_json::json!({"done": true, "failed": true,
            "error": if e.is_empty() { "no connection (is the test port open in the firewall?)".to_string() } else { e }}),
        );
        return;
    };
    *state.probe.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(serde_json::json!({"done": false, "stage": "waiting"}));
    let _g = PROBE_LOCK.lock().await;
    *state.probe.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(serde_json::json!({"done": false, "stage": "testing"}));
    let r = super::probe::measure(s, state.shared.clone()).await;
    *state.probe.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
}

/// Keeps the running tunnels equal to the wanted list.
pub struct Manager {
    running: tokio::sync::Mutex<HashMap<String, Running>>,
}

impl Default for Manager {
    fn default() -> Self {
        Manager {
            running: tokio::sync::Mutex::new(HashMap::new()),
        }
    }
}

impl Manager {
    pub async fn apply(&self, specs: Vec<Spec>) {
        // AmneziaWG interfaces are not engine links: they are handed to the awg worker
        let (aw, specs): (Vec<Spec>, Vec<Spec>) = specs.into_iter().partition(|s| s.awg.is_some());
        super::awg::set_desired(aw.into_iter().filter_map(|s| s.awg).collect());
        // Hysteria2 links run the official hysteria binary under systemd
        let (hy, specs): (Vec<Spec>, Vec<Spec>) = specs.into_iter().partition(|s| s.hy2.is_some());
        super::hy2t::set_desired(hy.into_iter().filter_map(|s| s.hy2).collect());
        let (fw, specs): (Vec<Spec>, Vec<Spec>) = specs.into_iter().partition(|s| s.fwd.is_some());
        super::kfwd::set_desired(fw.into_iter().filter_map(|s| s.fwd).collect());
        let (ku, specs): (Vec<Spec>, Vec<Spec>) = specs.into_iter().partition(|s| s.kup.is_some());
        super::kup::set_desired(ku.into_iter().filter_map(|s| s.kup).flatten().collect());
        let mut run = self.running.lock().await;
        let keys: Vec<String> = run.keys().cloned().collect();
        for k in keys {
            let keep = specs
                .iter()
                .any(|s| s.id == k && run.get(&k).map(|r| &r.spec == s).unwrap_or(false));
            if !keep {
                if let Some(r) = run.remove(&k) {
                    eprintln!("tunnel {}: stopped", k);
                    r.stop().await;
                }
            }
        }
        for s in specs {
            if s.id.is_empty() || run.contains_key(&s.id) {
                continue;
            }
            eprintln!(
                "tunnel {} ({}): starting as {} over {}",
                s.name, s.id, s.role, s.transport
            );
            run.insert(s.id.clone(), Running::start(s));
        }
    }

    pub async fn statuses(&self) -> Vec<Status> {
        let mut v: Vec<Status> = self
            .running
            .lock()
            .await
            .values()
            .map(|r| r.status())
            .collect();
        v.extend(
            tokio::task::spawn_blocking(super::awg::statuses)
                .await
                .unwrap_or_default(),
        );
        v.extend(
            tokio::task::spawn_blocking(super::hy2t::statuses)
                .await
                .unwrap_or_default(),
        );
        // 3.85: kfwd reads iptables counters: off the async workers like the others
        v.extend(
            tokio::task::spawn_blocking(super::kfwd::statuses)
                .await
                .unwrap_or_else(|e| {
                    eprintln!("tunnel: kfwd statuses: {}", e);
                    vec![]
                }),
        );
        v.extend(
            tokio::task::spawn_blocking(super::kup::statuses)
                .await
                .unwrap_or_default(),
        );
        v
    }
}

#[cfg(test)]
mod baseline_tests {
    use super::parse_ping;

    #[test]
    fn reads_avg_and_loss() {
        let ok = "PING 1.2.3.4 (1.2.3.4) 56(84) bytes of data.\n\
            64 bytes from 1.2.3.4: icmp_seq=1 ttl=52 time=41.2 ms\n\
            \n--- 1.2.3.4 ping statistics ---\n\
            6 packets transmitted, 6 received, 0% packet loss, time 5007ms\n\
            rtt min/avg/max/mdev = 40.1/42.3/45.0/1.2 ms\n";
        assert_eq!(parse_ping(ok), Some((42.3, 0.0)));

        let lossy = "--- h ping statistics ---\n\
            6 packets transmitted, 3 received, 50% packet loss, time 5010ms\n\
            rtt min/avg/max/mdev = 90.0/95.5/101.0/4.0 ms\n";
        assert_eq!(parse_ping(lossy), Some((95.5, 50.0)));

        let dead = "6 packets transmitted, 0 received, 100% packet loss, time 5100ms\n";
        assert_eq!(parse_ping(dead), None);
    }
}

#[cfg(test)]
mod path_mtu_tests {
    #[test]
    fn the_route_mtu_is_found() {
        assert_eq!(super::path_mtu(false, |_| true), Some(1500));
        assert_eq!(super::path_mtu(false, |_| false), None);
        // a route that passes 1420-byte packets: found within 8 bytes, never above
        let m = super::path_mtu(false, |p| p + 28 <= 1420).unwrap();
        assert!(m <= 1420 && m > 1420 - 8, "{}", m);
        let m = super::path_mtu(false, |p| p + 28 <= 1280).unwrap();
        assert!(m <= 1280 && m > 1272, "{}", m);
        // IPv6 headers are 48 bytes: the same route gives the same MTU, not 20 bytes too many
        let m = super::path_mtu(true, |p| p + 48 <= 1420).unwrap();
        assert!(m <= 1420 && m > 1420 - 8, "{}", m);
    }
}
