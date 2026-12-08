//! Sync users to nodes, count traffic, enforce limits.
//! One round at a time (sync_lock) so traffic is never counted twice.
use crate::db::{Node, User};
use crate::util::now;
use crate::wg::{self, PeerSpec, PeerStat};
use crate::App;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

#[derive(Serialize, Deserialize, Default)]
pub struct SyncReq {
    #[serde(default)]
    pub wg: Vec<PeerSpec>,
    #[serde(default)]
    pub awg: Vec<PeerSpec>,
    /// sub code -> username (Hysteria2)
    #[serde(default)]
    pub hy2: HashMap<String, String>,
    /// username -> (max connections, online across all nodes)
    #[serde(default)]
    pub limits: HashMap<String, (i64, i64)>,
    /// MIX+ was removed: the panel always sends `{}` here, which an agent that still has MIX+ reads
    /// as "everything off" (it stops it and closes its port). Newer agents ignore it.
    #[serde(default)]
    pub kcore: Option<serde_json::Value>,
    /// WireGuard / AmneziaWG / Hysteria2 switched off on this server ("wg", "awg", "hy2"): stopped and
    /// their ports closed (see `cores::apply`); an older agent ignores it but gets no users for them
    #[serde(default)]
    pub off: Vec<String>,
    /// connection limit: addresses of extra devices on one WireGuard / AmneziaWG config, dropped by the
    /// firewall here ("wg 1.2.3.4:5678")
    #[serde(default)]
    pub block: Vec<String>,
    /// connection limit: Hysteria2 sessions each user at their limit may have on this server
    /// (username -> sessions); more are dropped here and refused at login
    #[serde(default)]
    pub hy2_cap: HashMap<String, i64>,
    /// automatic MTU: interface -> MTU ("wg0" -> 1320) worked out by the panel (`mtu.rs`); empty =
    /// leave them; an older agent ignores it
    #[serde(default)]
    pub mtu: HashMap<String, u16>,
}

#[derive(Serialize, Deserialize, Default)]
pub struct SyncResp {
    #[serde(default)]
    pub wg: HashMap<String, PeerStat>,
    #[serde(default)]
    pub awg: HashMap<String, PeerStat>,
    #[serde(default)]
    pub hy2: HashMap<String, (i64, i64)>,
    #[serde(default)]
    pub hy2_online: HashMap<String, i64>,
    /// this server's clock (unix seconds) when it answered: handshake times are compared with it,
    /// not with the panel's clock (an older node sends 0)
    #[serde(default)]
    pub now: i64,
}

fn loadavg() -> String {
    std::fs::read_to_string("/proc/loadavg")
        .unwrap_or_default()
        .split_whitespace()
        .take(3)
        .collect::<Vec<_>>()
        .join(" ")
}

/// This server's keys, ports and params (used to build client configs)
pub fn local_info(app: &App) -> Value {
    let e = &app.env;
    let g = |k: &str| e.get(k).cloned().unwrap_or_default();
    json!({
        "wg_pub": wg::iface_pub("wg"), "wg_port": wg::listen_port("wg"),
        "awg_pub": wg::iface_pub("awg"), "awg_port": wg::listen_port("awg"),
        "awg": wg::awg_params(),
        "hy2_port": g("HY2_PORT"), "hy2_obfs": g("HY2_OBFS"), "hy2_sni": g("DOMAIN"),
        "hy2_insecure": g("HY2_INSECURE"),
        // 3.85.2: this agent opens sealed bodies (`sign::seal_body`): the panel seals what it sends over plain http
        "seal": true,
        // 3.85.2: Hysteria2 runs without Kanki's ACL here (it did not start with it): shown as a problem in the panel
        "hy2_acl_off": crate::hy2::acl_off(),
        "services": crate::admin::service_states(), "version": crate::VERSION, "load": loadavg(),
        "stats": crate::admin::node_stats(),
    })
}

/// `local_info` off the async workers: it runs `systemctl` for every service and reads /proc, which
/// would hold a worker thread (and every request waiting on it) for a moment on each round
pub async fn local_info_async(app: &Arc<App>) -> Value {
    let a = app.clone();
    tokio::task::spawn_blocking(move || local_info(&a))
        .await
        .unwrap_or_else(|_| json!({}))
}

/// Apply on this server
pub async fn apply_local(app: &App, req: SyncReq) -> SyncResp {
    // Hysteria's ACL and auth key: until both are in place they are tried again on every round (one at a time)
    static HY2_SAFE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static HY2_SAFE_RUN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    if !HY2_SAFE.load(std::sync::atomic::Ordering::Acquire) {
        let done = tokio::task::spawn_blocking(|| {
            let _g = HY2_SAFE_RUN.lock().unwrap_or_else(|e| e.into_inner());
            if HY2_SAFE.load(std::sync::atomic::Ordering::Acquire) {
                return;
            }
            let r = crate::hy2::ensure_acl().and_then(|_| crate::hy2::ensure_auth_key());
            match r {
                Ok(()) => HY2_SAFE.store(true, std::sync::atomic::Ordering::Release),
                // an empty error: a refused ACL waiting for its next try (already said once)
                Err(e) if e.is_empty() => {}
                Err(e) => eprintln!("hysteria2: {} (tried again later)", e),
            }
        })
        .await;
        if let Err(e) = done {
            eprintln!("hysteria2: the ACL / auth key task failed: {}", e);
        }
    }
    // 3.68: users no longer allowed (deleted, disabled, frozen, expired, over their data) are cut off at once
    let gone = {
        let mut cur = app.hy2_allowed.lock().unwrap_or_else(|e| e.into_inner());
        let gone = crate::hy2::revoked(&cur, &req.hy2);
        *cur = req.hy2.clone();
        gone
    };
    *app.limits.lock().unwrap_or_else(|e| e.into_inner()) = req.limits.clone();
    let hy2_names: HashSet<String> = req.hy2.values().cloned().collect();
    let block = req.block.clone();
    if let Err(e) = tokio::task::spawn_blocking(move || crate::wg::set_blocked(&block)).await {
        eprintln!("wg: the block-list task failed: {}", e);
    }
    // WireGuard / AmneziaWG users never reach the management ports or private networks (3.68)
    let env = app.env.clone();
    match tokio::task::spawn_blocking(move || crate::isolate::apply(&env)).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => eprintln!("isolate: {} (tried again on the next round)", e),
        Err(e) => eprintln!("isolate: the task failed: {}", e),
    }
    let off = req.off.clone();
    if let Err(e) = tokio::task::spawn_blocking(move || crate::cores::apply(&off)).await {
        eprintln!("cores: the switch-off task failed: {}", e);
    }
    let (wgv, awgv, mtu) = (req.wg, req.awg, req.mtu);
    let (w, a) = tokio::task::spawn_blocking(move || {
        let r = (wg::apply("wg", &wgv), wg::apply("awg", &awgv));
        crate::mtu::apply_ifaces(&mtu);
        r
    })
    .await
    .unwrap_or_default();
    let port = app.env.get("HY2_STATS_PORT").cloned().unwrap_or_default();
    let secret = app.env.get("HY2_SECRET").cloned().unwrap_or_default();
    crate::hy2::kick(&port, &secret, &gone).await;
    let hy2 = crate::hy2::traffic(&port, &secret).await;
    let mut hy2_online = crate::hy2::online(&port, &secret).await;
    // a ping session next to a real one is no device: where Hysteria tells which of its connections
    // moved data, a user counts as many devices as moved data (at least one, at most what is open)
    if let Some(real) = crate::hy2::moving(&port, &secret, now()).await {
        for (k, c) in hy2_online.iter_mut() {
            *c = hy2_devices(*c, real.get(k).copied().unwrap_or(0));
        }
    }
    *hy2_caps().lock().unwrap_or_else(|e| e.into_inner()) = req.hy2_cap.clone();
    // disconnect Hysteria2 users who are no longer allowed (expired / over quota / disabled)
    let mut kick: Vec<String> = hy2_online
        .keys()
        .filter(|k| !hy2_names.contains(*k))
        .cloned()
        .collect();
    // more sessions here than the limit leaves for this server: Hysteria can only drop all sessions of
    // a user, and the login check then lets back in no more than allowed
    for (k, c) in hy2_online.iter() {
        if req.hy2_cap.get(k).is_some_and(|cap| c > cap) && !kick.contains(k) {
            kick.push(k.clone());
        }
    }
    crate::hy2::kick(&port, &secret, &kick).await;
    let mut rep: HashMap<String, i64> = HashMap::new();
    for (k, v) in hy2_online.iter() {
        *rep.entry(k.clone()).or_default() += v;
    }
    *app.reported.lock().unwrap_or_else(|e| e.into_inner()) = rep;
    // the firewall rule an older version opened for MIX+ is closed once
    static MIXPLUS_GONE: std::sync::Once = std::sync::Once::new();
    MIXPLUS_GONE.call_once(|| {
        tokio::task::spawn_blocking(|| crate::fw::close("kcore"));
    });
    SyncResp {
        wg: w,
        awg: a,
        hy2,
        hy2_online,
        now: now(),
    }
}

/// Retired cores: microtun and KPING (3.60) and the removed gaming core (3.85). What they left on a server
/// that ran them: the firewall rules of their ports, the NAT of their address ranges, their cache files. Once a
/// start, by the node and by the tunnel agent; every step is harmless where there is nothing to take away.
pub fn forget_retired() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        retire_emergency();
        retire_gaming_core();
        for k in ["mtun", "kping", "kpcore"] {
            crate::fw::close(k);
        }
        crate::mtu::forget_iface("mtun0");
        for f in [
            "/var/lib/kanki/kping.json",
            "/var/lib/kanki/kping-node.json",
        ] {
            if let Err(e) = crate::hy2::remove_if_present(f) {
                eprintln!("retire: {}: {}", f, e);
            }
        }
        for (subnet, iface) in [
            ("10.79.0.0/16", "mtun0"),
            ("10.80.0.0/16", "mtun0"),
            ("10.81.0.0/16", "kping0"),
        ] {
            let rules: [&[&str]; 4] = [
                &[
                    "-t",
                    "nat",
                    "POSTROUTING",
                    "-s",
                    subnet,
                    "!",
                    "-o",
                    iface,
                    "-j",
                    "MASQUERADE",
                ],
                &["-t", "filter", "FORWARD", "-i", iface, "-j", "ACCEPT"],
                &[
                    "-t",
                    "filter",
                    "FORWARD",
                    "-o",
                    iface,
                    "-m",
                    "conntrack",
                    "--ctstate",
                    "RELATED,ESTABLISHED",
                    "-j",
                    "ACCEPT",
                ],
                &[
                    "-t",
                    "mangle",
                    "FORWARD",
                    "-o",
                    iface,
                    "-p",
                    "tcp",
                    "--tcp-flags",
                    "SYN,RST",
                    "SYN",
                    "-j",
                    "TCPMSS",
                    "--clamp-mss-to-pmtu",
                ],
            ];
            for r in rules {
                // the same rule may have been put in twice; take every copy (at most a few)
                for _ in 0..4 {
                    let mut a: Vec<&str> = vec![r[0], r[1], "-D", r[2]];
                    a.extend(&r[3..]);
                    let ok = std::process::Command::new("iptables")
                        .args(&a)
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .status()
                        .map(|x| x.success())
                        .unwrap_or(false);
                    if !ok {
                        break;
                    }
                }
            }
        }
    });
}

/// 3.65: the emergency chat is gone. What it left on a server that ran it goes with it: the service, its
/// firewall port, its config (the message signing key and the admin password hash) and its messages.
fn retire_emergency() {
    const UNIT_FILE: &str = "/etc/systemd/system/kanki-emergency.service";
    if std::path::Path::new(UNIT_FILE).exists() {
        match std::process::Command::new("systemctl")
            .args(["disable", "--now", "-q", "kanki-emergency.service"])
            .output()
        {
            Ok(o) if !o.status.success() => eprintln!(
                "retire emergency chat: systemctl disable failed ({})",
                o.status
            ),
            Ok(_) => {}
            Err(e) => eprintln!("retire emergency chat: cannot run systemctl: {}", e),
        }
        remove_logged(UNIT_FILE, false);
        if let Err(e) = std::process::Command::new("systemctl")
            .arg("daemon-reload")
            .output()
        {
            eprintln!("retire emergency chat: cannot reload systemd: {}", e);
        }
    }
    crate::fw::close("emergency");
    remove_logged("/etc/kanki/emergency.json", false);
    remove_logged("/var/lib/kanki/emergency", true);
}

/// 3.85: the gaming core of the Kanki app is removed from Kanki. What an older version left on a server that ran it
/// goes: its service, program, settings and keys, its port-range NAT rules and its firewall ports.
fn retire_gaming_core() {
    const UNIT: &str = "kanki-mix.service";
    const UNIT_FILE: &str = "/etc/systemd/system/kanki-mix.service";
    if std::path::Path::new(UNIT_FILE).exists() {
        match std::process::Command::new("systemctl")
            .args(["disable", "--now", "-q", UNIT])
            .output()
        {
            Ok(o) if !o.status.success() => eprintln!(
                "retire gaming core: systemctl disable failed ({})",
                o.status
            ),
            Ok(_) => {}
            Err(e) => eprintln!("retire gaming core: cannot run systemctl: {}", e),
        }
        remove_logged(UNIT_FILE, false);
        if let Err(e) = std::process::Command::new("systemctl")
            .arg("daemon-reload")
            .output()
        {
            eprintln!("retire gaming core: cannot reload systemd: {}", e);
        }
    }
    remove_logged("/usr/local/bin/kanki-mix-server", false);
    remove_logged("/etc/kanki/kmix", true);
    for ipt in ["iptables", "ip6tables"] {
        for rule in hop_rules(ipt) {
            let mut a: Vec<&str> = vec!["-w", "-t", "nat", "-D"];
            a.extend(rule.split_whitespace().skip(1));
            match std::process::Command::new(ipt).args(&a).output() {
                Ok(o) if !o.status.success() => eprintln!(
                    "retire gaming core: {} could not delete a NAT rule ({})",
                    ipt, o.status
                ),
                Ok(_) => {}
                Err(e) => eprintln!("retire gaming core: cannot run {}: {}", ipt, e),
            }
        }
    }
    crate::fw::close("kmix");
}

/// The NAT PREROUTING rules the retired gaming core left (`-A PREROUTING … kanki-mix-hop …`); none when the
/// table cannot be read (no iptables, no NAT)
fn hop_rules(ipt: &str) -> Vec<String> {
    match std::process::Command::new(ipt)
        .args(["-w", "-t", "nat", "-S", "PREROUTING"])
        .output()
    {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter(|l| {
                l.starts_with("-A PREROUTING ")
                    && l.split_whitespace()
                        .any(|w| w.trim_matches('"') == "kanki-mix-hop")
            })
            .map(|l| l.replace('"', ""))
            .collect(),
        _ => vec![],
    }
}

/// Removes a file or a folder; a missing one is fine, any other failure is logged
fn remove_logged(path: &str, dir: bool) {
    let r = if dir {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    if let Err(e) = r {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("cannot remove {}: {}", path, e);
        }
    }
}

/// Hysteria2 devices of a user on this server: `open` sessions, `real` of them seen moving data (a
/// session that only logged in is a ping). When none is seen moving, the sessions may move only UDP
/// (no streams to see): every open one counts, so many UDP-only devices never pass as one.
fn hy2_devices(open: i64, real: i64) -> i64 {
    if real > 0 {
        open.min(real)
    } else {
        open
    }
}

/// Hysteria2 sessions per user this server may have now (set on every sync; empty = no cap)
fn hy2_caps() -> &'static Mutex<HashMap<String, i64>> {
    static C: std::sync::OnceLock<Mutex<HashMap<String, i64>>> = std::sync::OnceLock::new();
    C.get_or_init(Default::default)
}

/// when each switched-off node was last given its empty user list
fn off_checked() -> &'static std::sync::Mutex<HashMap<String, i64>> {
    static M: std::sync::OnceLock<std::sync::Mutex<HashMap<String, i64>>> =
        std::sync::OnceLock::new();
    M.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// Is a WireGuard / AmneziaWG key with a recent handshake really in use? The Kanki apps "ping" every
/// server with a real handshake of the user's key (about 240 bytes, then nothing); that is not a
/// connection. A key counts once it moved real data (1 KB) and stays counted while anything moves
/// (keepalives every 25 s) within `LIVE_FOR` seconds; extra sync rounds a second apart change nothing.
fn live_peer(uid: i64, node: &str, proto: &str, moved: i64, now: i64) -> bool {
    static LIVE: std::sync::OnceLock<Mutex<HashMap<(i64, String, String), i64>>> =
        std::sync::OnceLock::new();
    let mut live = LIVE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let key = (uid, node.to_string(), proto.to_string());
    let was = live.get(&key).copied();
    // a key that was last counted long ago (closed, then opened again) is new: one ping must not make
    // it a device. Rounds of keepalives only come 30 s or more apart, so the gap is wider than LIVE_FOR.
    let recent = was.is_some_and(|t| now - t < NEW_AFTER);
    if moved >= 1024 || (moved > 0 && recent) {
        live.insert(key, now);
        return true;
    }
    // a little data in two rounds in a row (an idle phone's keepalives every 25 s: it never moves 1 KB in
    // one round, so after a panel restart it stayed «0 connections»); a ping moves data in one round only
    static SMALL: std::sync::OnceLock<Mutex<HashMap<(i64, String, String), i64>>> =
        std::sync::OnceLock::new();
    let mut small = SMALL
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if moved > 0 {
        match small.get(&key).copied() {
            Some(t) if now - t >= 20 && now - t < NEW_AFTER => {
                small.remove(&key);
                live.insert(key, now);
                return true;
            }
            Some(t) if now - t < 20 => {}
            _ => {
                small.insert(key.clone(), now);
            }
        }
    }
    small.retain(|_, t| now - *t < NEW_AFTER);
    // keys of users and servers that are gone: nothing needs them after NEW_AFTER
    live.retain(|_, t| now - *t < NEW_AFTER);
    match was {
        Some(t) if now - t < LIVE_FOR => true,
        _ => {
            live.remove(&key);
            false
        }
    }
}

/// A Hysteria2 session the server reports: it counts once it moved real data
/// (1 KB) and then for as long as the server keeps it. A ping logs in and leaves without moving data.
fn sessions() -> &'static Mutex<HashMap<(i64, String, String), i64>> {
    static S: std::sync::OnceLock<Mutex<HashMap<(i64, String, String), i64>>> =
        std::sync::OnceLock::new();
    S.get_or_init(Default::default)
}

/// 3.58.1: a session counts while it moves data, and `LIVE_FOR` after its last data, like WireGuard. Before, it
/// counted for as long as the server kept it (Hysteria2 up to minutes), so a one-device user
/// who switched to another protocol stayed shut out that long: the old session held the one place.
fn live_session(uid: i64, node: &str, proto: &str, moved: i64) -> bool {
    let mut s = sessions().lock().unwrap_or_else(|e| e.into_inner());
    let key = (uid, node.to_string(), proto.to_string());
    let t = now();
    if moved >= 1024 || (moved > 0 && s.contains_key(&key)) {
        s.insert(key, t);
        return true;
    }
    let live = s.get(&key).is_some_and(|last| t - last < LIVE_FOR);
    // sessions of a server that stopped answering are never forgotten by `forget_sessions`: they go once stale
    s.retain(|_, last| t - *last < NEW_AFTER);
    live
}

/// Forget the sessions of `node` that are no longer open there
fn forget_sessions(node: &str, open: impl Fn(i64, &str) -> bool) {
    sessions()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(u, n, p), _| n != node || open(*u, p));
}

/// How long a WireGuard / AmneziaWG key or a Hysteria2 session counts as connected after the last data it moved.
/// 3.85: 75 s, not 30: keepalives come every 25 s and rounds 30 s apart, so an idle phone often showed one round
/// with nothing moved and dropped out of «connected» (and its place under the limit) between two of its keepalives.
const LIVE_FOR: i64 = 75;
/// … and after how long without data it is a new key that has to move 1 KB again
const NEW_AFTER: i64 = 120;

/// The connection limit of an account counts devices, over every server, protocol and app: a config
/// copied to several devices is several connections. Once a user has as many live devices as allowed,
/// every other server and protocol is shut for that user (the WireGuard / AmneziaWG key, the Hysteria2
/// user is taken off there) and an extra device on a config already in use is
/// dropped by its address (WireGuard / AmneziaWG) or refused at login (Hysteria2). The devices that came first keep working;
/// once one of them ends, another may connect. Pings and subscription views never count.
#[derive(Default)]
pub struct Limits {
    /// when each live connection (user, node, protocol) was first seen
    since: HashMap<(i64, String, String), i64>,
    /// the live connections of the last round (kept for a node that does not answer)
    last: Vec<(i64, String, String, i64)>,
    /// users at their limit: the devices allowed on each (node, protocol); anything else is shut
    open: HashMap<i64, HashMap<(String, String), i64>>,
    /// addresses of extra devices dropped on a WireGuard / AmneziaWG config, until a device of that
    /// user ends (they stay out of sight while dropped, so they are kept here)
    blocked: HashMap<(i64, String, String), Vec<String>>,
    /// when each node last answered (what a silent node had is kept only for `CARRY_FOR`)
    heard: HashMap<String, i64>,
}

/// How long the connections of a node that stopped answering are still counted
const CARRY_FOR: i64 = 120;

impl Limits {
    /// One sync round: `units` are the live connections (user, node, protocol, devices) of the nodes in
    /// `answered`; `eps` the addresses of the devices on one WireGuard / AmneziaWG key, oldest first.
    /// True when something was shut, dropped or let in.
    pub fn round(
        &mut self,
        units: &[(i64, String, String, i64)],
        eps: &HashMap<(i64, String, String), Vec<String>>,
        answered: &HashSet<String>,
        max: &HashMap<i64, i64>,
        now: i64,
    ) -> bool {
        for n in answered {
            self.heard.insert(n.clone(), now);
        }
        self.heard.retain(|_, t| now - *t < 86_400);
        // a node that did not answer keeps what it had, for a while: a node that is gone for good must
        // not keep its users out of every other server
        let heard = &self.heard;
        let mut all: Vec<(i64, String, String, i64)> = vec![];
        let mut at: HashMap<(i64, String, String), usize> = HashMap::new();
        let kept = self.last.iter().filter(|x| {
            !answered.contains(&x.1) && heard.get(&x.1).is_some_and(|t| now - t < CARRY_FOR)
        });
        for x in units.iter().chain(kept) {
            // the same user, node and protocol twice (two devices on one config) is that many devices
            match at.get(&(x.0, x.1.clone(), x.2.clone())) {
                Some(i) => all[*i].3 += x.3,
                None => {
                    at.insert((x.0, x.1.clone(), x.2.clone()), all.len());
                    all.push(x.clone());
                }
            }
        }
        self.last = all.clone();
        let live: HashSet<(i64, String, String)> = all
            .iter()
            .map(|(u, n, p, _)| (*u, n.clone(), p.clone()))
            .collect();
        self.since.retain(|k, _| live.contains(k));
        for k in &live {
            self.since.entry(k.clone()).or_insert(now);
        }
        let (open_before, blocked_before) = (self.open.clone(), self.blocked.clone());
        // a config that ended frees its dropped devices
        self.blocked.retain(|k, _| live.contains(k));
        let mut per: HashMap<i64, Vec<(i64, String, String, i64)>> = HashMap::new();
        for (u, n, p, c) in all {
            let t = self
                .since
                .get(&(u, n.clone(), p.clone()))
                .copied()
                .unwrap_or(now);
            per.entry(u).or_default().push((t, n, p, c));
        }
        self.open.clear();
        for (u, mut list) in per {
            let m = max.get(&u).copied().unwrap_or(0);
            let total: i64 = list.iter().map(|x| x.3).sum();
            if m <= 0 || total < m {
                // a place is free: dropped devices may come back
                self.blocked.retain(|k, _| k.0 != u);
                continue;
            }
            // oldest first (ties by node and protocol, so every round decides the same way)
            list.sort_by(|a, b| (a.0, &a.1, &a.2).cmp(&(b.0, &b.1, &b.2)));
            let mut left = m;
            let open = self.open.entry(u).or_default();
            for (_, n, p, c) in list {
                let take = c.min(left);
                left -= take;
                if take > 0 {
                    *open.entry((n.clone(), p.clone())).or_default() += take;
                }
                let xray = p == "xray";
                let key = (u, n, p);
                if take < c {
                    if let Some(addrs) = eps.get(&key) {
                        let b = self.blocked.entry(key).or_default();
                        // Xray counts networks (3.77.3): the first `take` networks stay, every address of the others goes
                        let mut nets: Vec<String> = vec![];
                        for (i, a) in addrs.iter().enumerate() {
                            let extra = if xray {
                                let net = crate::xray::panel::ip_net(a);
                                let k = nets.iter().position(|x| *x == net).unwrap_or_else(|| {
                                    nets.push(net);
                                    nets.len() - 1
                                });
                                k >= take as usize
                            } else {
                                i >= take as usize
                            };
                            if extra && !b.contains(a) {
                                b.push(a.clone());
                            }
                        }
                    }
                }
            }
        }
        self.blocked.retain(|_, v| !v.is_empty());
        self.open != open_before || self.blocked != blocked_before
    }

    /// Servers that are switched off or removed serve nobody: what they had is not kept
    pub fn keep_nodes(&mut self, keep: impl Fn(&str) -> bool) {
        self.last.retain(|x| keep(&x.1));
    }

    /// The users this server and protocol is shut for now
    pub fn shut_on(&self, node: &str, proto: &str) -> Vec<i64> {
        let k = (node.to_string(), proto.to_string());
        let mut v: Vec<i64> = self
            .open
            .iter()
            .filter(|(_, s)| !s.contains_key(&k))
            .map(|(u, _)| *u)
            .collect();
        v.sort();
        v
    }

    /// Someone is at the limit: rounds come quicker, so a place that frees up opens soon
    pub fn busy(&self) -> bool {
        !self.open.is_empty()
    }

    /// Is this server and protocol shut for the user now?
    pub fn is_shut(&self, user: i64, node: &str, proto: &str) -> bool {
        self.open
            .get(&user)
            .is_some_and(|s| !s.contains_key(&(node.to_string(), proto.to_string())))
    }

    /// How many devices the user may have on this server and protocol now (None = no limit reached)
    pub fn allowed(&self, user: i64, node: &str, proto: &str) -> Option<i64> {
        self.open.get(&user).map(|s| {
            s.get(&(node.to_string(), proto.to_string()))
                .copied()
                .unwrap_or(0)
        })
    }

    /// The addresses to drop on a node: "wg 1.2.3.4:5678"
    pub fn blocks_on(&self, node: &str) -> Vec<String> {
        let mut v: Vec<String> = self
            .blocked
            .iter()
            .filter(|(k, _)| k.1 == node && k.2 != "xray")
            .flat_map(|(k, a)| a.iter().map(move |x| format!("{} {}", k.2, x)))
            .collect();
        v.sort();
        v
    }

    /// The devices dropped on a node for a protocol: (user, address)
    pub fn dropped_on(&self, node: &str, proto: &str) -> Vec<(i64, String)> {
        let mut v: Vec<(i64, String)> = self
            .blocked
            .iter()
            .filter(|(k, _)| k.1 == node && k.2 == proto)
            .flat_map(|(k, a)| a.iter().map(move |x| (k.0, x.clone())))
            .collect();
        v.sort();
        v
    }

    /// Is this device of the user dropped there now?
    pub fn is_dropped(&self, user: i64, node: &str, proto: &str, addr: &str) -> bool {
        self.blocked
            .get(&(user, node.to_string(), proto.to_string()))
            .is_some_and(|v| v.iter().any(|x| x == addr))
    }
}

pub fn limits() -> &'static Mutex<Limits> {
    static L: std::sync::OnceLock<Mutex<Limits>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default)
}

/// Live Hysteria2 sessions of a user on this server (a ping session next to one that moved data is
/// not counted, as in the sync rounds)
pub async fn live_sessions(app: &App, username: &str) -> i64 {
    let port = app.env.get("HY2_STATS_PORT").cloned().unwrap_or_default();
    let secret = app.env.get("HY2_SECRET").cloned().unwrap_or_default();
    let h = crate::hy2::online(&port, &secret)
        .await
        .get(username)
        .copied()
        .unwrap_or(0);
    match crate::hy2::moving_known(username, now()) {
        Some(real) if h > 0 => hy2_devices(h, real),
        _ => h,
    }
}

/// Logins let in during the last seconds: Hysteria lists a session only after its login, so two
/// logins at the same moment must not both see the place free
#[derive(Default)]
struct Grants(HashMap<String, Vec<std::time::Instant>>);

const GRANT_FOR: std::time::Duration = std::time::Duration::from_secs(3);

impl Grants {
    fn recent(&mut self, user: &str, at: std::time::Instant) -> i64 {
        let v = self.0.entry(user.to_string()).or_default();
        v.retain(|t| at.saturating_duration_since(*t) < GRANT_FOR);
        v.len() as i64
    }
    fn note(&mut self, user: &str, at: std::time::Instant) {
        self.0.entry(user.to_string()).or_default().push(at);
        self.0.retain(|_, v| !v.is_empty());
    }
}

fn grants() -> &'static Mutex<Grants> {
    static G: std::sync::OnceLock<Mutex<Grants>> = std::sync::OnceLock::new();
    G.get_or_init(Default::default)
}

/// One Hysteria2 login at a time per user (the count and the grant go together)
fn login_lock(user: &str) -> Arc<tokio::sync::Mutex<()>> {
    static L: std::sync::OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
        std::sync::OnceLock::new();
    let mut m = L
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // 3.85: a lock nobody holds or waits on is dropped (the map held every name that ever logged in)
    if m.len() >= 256 {
        m.retain(|_, l| Arc::strong_count(l) > 1);
    }
    m.entry(user.to_string()).or_default().clone()
}

/// Connection-limit check used by Hysteria2 auth
pub async fn conn_allowed(app: &App, username: &str) -> bool {
    let (max, total) = app
        .limits
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(username)
        .copied()
        .unwrap_or((0, 0));
    if max <= 0 {
        return true;
    }
    let lock = login_lock(username);
    let _one = lock.lock().await;
    let reported = app
        .reported
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(username)
        .copied()
        .unwrap_or(0);
    let elsewhere = (total - reported).max(0);
    let cap = hy2_caps()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(username)
        .copied();
    let live = live_sessions(app, username).await;
    let t = std::time::Instant::now();
    let mut g = grants().lock().unwrap_or_else(|e| e.into_inner());
    let here = live + g.recent(username, t);
    let ok = elsewhere + here < max && cap.is_none_or(|c| here < c);
    if ok {
        g.note(username, t);
    }
    ok
}

fn desired_for(app: &App, users: &[User], n: &Node) -> (SyncReq, Vec<(i64, String, String)>) {
    // (user_id, proto, pubkey)
    let info = crate::api::node_info(n);
    let has = |k: &str| info[k].as_str().map(|s| !s.is_empty()).unwrap_or(false);
    let off = crate::cores::off_list(app, &n.id);
    let is_off = |c: &str| off.iter().any(|x| x == c);
    let (wg_on, awg_on) = (
        has("wg_pub") && !is_off("wg"),
        has("awg_pub") && !is_off("awg"),
    );
    let limit_on = app.db.get("conn_limit_on") != "0";
    let mut req = SyncReq::default();
    let mut map = vec![];
    let lim = limits().lock().unwrap_or_else(|e| e.into_inner());
    let shut = |u: &User, p: &str| lim.is_shut(u.id, &n.id, p);
    // drain: no new users here, on any core; the users assigned by name or there when it was drained stay
    let keep = app.db.drain_keep(n);
    let here: Vec<&User> = users
        .iter()
        .filter(|u| u.active() && app.db.serves(u, n, keep.as_ref()))
        .collect();
    req.kcore = Some(serde_json::json!({}));
    req.block = lim.blocks_on(&n.id);
    req.off = off.clone();
    req.mtu = crate::mtu::ifaces(app, n);
    for u in here.iter().copied() {
        for (proto, on) in [("wg", wg_on), ("awg", awg_on)] {
            if !on || !u.has_proto(proto) || shut(u, proto) {
                continue;
            }
            if let Some(p) = app.db.ensure_peer(u.id, &n.id, proto) {
                let spec = PeerSpec {
                    pubkey: p.pubkey.clone(),
                    psk: p.psk.clone(),
                    ip: p.ip.clone(),
                };
                if proto == "wg" {
                    req.wg.push(spec)
                } else {
                    req.awg.push(spec)
                }
                map.push((u.id, proto.to_string(), p.pubkey));
            }
        }
        if u.has_proto("hy2") && !is_off("hy2") && !shut(u, "hy2") {
            // the links carry the derived password; a link made before 3.51 carries the code, which the node only
            // gets as a one-way digest (3.85.2: the code itself never leaves the panel)
            req.hy2
                .insert(crate::creds::hy2_pass(u), u.username.clone());
            req.hy2
                .insert(crate::hy2::code_key(&u.code), u.username.clone());
            if let Some(a) = lim.allowed(u.id, &n.id, "hy2") {
                req.hy2_cap.insert(u.username.clone(), a);
            }
        }
        req.limits.insert(
            u.username.clone(),
            (if limit_on { u.max_conn } else { 0 }, u.online),
        );
    }
    (req, map)
}

/// One sync round over every enabled node
pub async fn sync_all(app: &Arc<App>) {
    let _round = app.sync_lock.lock().await;
    let users = app.db.users();
    let mut online: HashMap<i64, i64> = HashMap::new();
    let mut seen: HashMap<i64, i64> = HashMap::new();
    let mut add_bytes: HashMap<i64, i64> = HashMap::new();
    // the same bytes by where they came from ("server · protocol"), to say where a user who was already
    // out of data or time still moved data
    let mut by_src: HashMap<i64, Vec<(String, i64)>> = HashMap::new();
    let by_name: HashMap<String, i64> = users.iter().map(|u| (u.username.clone(), u.id)).collect();
    // every live connection of this round: (user, node, protocol, devices)
    let mut units: Vec<(i64, String, String, i64)> = vec![];
    let mut answered: HashSet<String> = HashSet::new();
    let mut eps: HashMap<(i64, String, String), Vec<String>> = HashMap::new();
    // 3.85: the peers' new counters, saved with the users' traffic in one transaction at the end of the round
    // (before, each was its own write: a failure between them counted bytes twice or never)
    let mut peer_writes: Vec<PeerWrite> = vec![];

    let all_nodes = app.db.nodes();
    let enabled: HashSet<String> = all_nodes
        .iter()
        .filter(|n| n.enabled)
        .map(|n| n.id.clone())
        .collect();
    // a node whose VPN is switched off serves nobody: its users are taken off (an empty sync), so a
    // relay server keeps its ports free and an old peer cannot keep using it. These run beside the
    // enabled ones, with a short timeout: an unreachable one must not hold the round.
    let mut off_jobs = vec![];
    for n in all_nodes.iter().filter(|n| !n.enabled).cloned() {
        // the panel server's own info (version, services, load) stays fresh while its VPN is off too
        if n.id == "local" {
            db_log(
                app,
                "UPDATE nodes SET info=?1 WHERE id='local'",
                &[&local_info_async(app).await.to_string()],
            );
        }
        // once it is empty (or did not answer), checked again every 5 minutes
        {
            let mut g = off_checked().lock().unwrap_or_else(|e| e.into_inner());
            let last = g.get(&n.id).copied().unwrap_or(0);
            if (n.sync_state == "off" || !n.online) && last > 0 && now() - last < 300 {
                continue;
            }
            g.insert(n.id.clone(), now());
        }
        off_jobs.push(async move {
            let empty = SyncReq {
                kcore: Some(serde_json::json!({})),
                ..Default::default()
            };
            let local = n.id == "local";
            // 3.85: the answer carries the last counters of the users taken off: they are counted too
            let resp = if local {
                Some(apply_local(app, empty).await)
            } else {
                tokio::time::timeout(OFF_TIMEOUT, remote_sync(app, &n, &empty))
                    .await
                    .ok()
                    .and_then(|r| r.ok())
            };
            let ok = resp.is_some();
            let info = if ok && !local {
                tokio::time::timeout(
                    OFF_TIMEOUT,
                    remote_info(app, &n.address, &n.token, n.insecure),
                )
                .await
                .ok()
                .flatten()
            } else {
                None
            };
            (n, resp, info)
        });
    }
    // every server is asked at the same time: one that does not answer must not hold the round (traffic,
    // limits and who is online) for everyone else
    let mut jobs = vec![];
    for mut n in all_nodes.into_iter().filter(|n| n.enabled) {
        let local = n.id == "local";
        if local {
            let info = local_info_async(app).await.to_string();
            db_log(app, "UPDATE nodes SET info=?1 WHERE id='local'", &[&info]);
            n.info = info;
        }
        let (req, map) = desired_for(app, &users, &n);
        jobs.push(async move {
            let want = req.wg.len() + req.awg.len();
            let resp: Result<SyncResp, String> = if local {
                Ok(apply_local(app, req).await)
            } else {
                remote_sync(app, &n, &req).await
            };
            (n, map, want, resp)
        });
    }
    let (offs, results) = futures_util::future::join(
        futures_util::future::join_all(off_jobs),
        futures_util::future::join_all(jobs),
    )
    .await;
    for (n, resp, info) in offs {
        // "off" only once it really took the empty list
        let ok = resp.is_some();
        let state = if ok { "off" } else { "offline" };
        db_log(
            app,
            "UPDATE nodes SET online=?1, sync_state=?2 WHERE id=?3",
            &[&(ok as i64), &state, &n.id],
        );
        if let Some(info) = info {
            crate::srvtraffic::note(app, &format!("n:{}", n.id), &info["stats"]["net"]);
            db_log(
                app,
                "UPDATE nodes SET info=?1, last_sync=?2 WHERE id=?3",
                &[&info.to_string(), &now(), &n.id],
            );
        }
        if let Some(resp) = resp {
            let before = add_bytes.clone();
            count_taken_off(
                app,
                &n.id,
                &resp,
                &HashSet::new(),
                &mut add_bytes,
                &mut peer_writes,
            );
            count_hy2(&resp, &by_name, &mut add_bytes);
            note_sources(&n.name, &[], &before, &add_bytes, &mut by_src);
        }
        crate::live::set_vpn(&n.id, &n.name, vec![]);
    }
    for (n, map, want, resp) in results {
        let local = n.id == "local";
        let ok = resp.is_ok();
        let state = match &resp {
            // a pin mismatch is not just "offline": it is logged and kept apart
            Err(e) if e.contains(crate::pin::MISMATCH) => "pin mismatch",
            Err(_) => "offline",
            Ok(r) => {
                let have = map
                    .iter()
                    .filter(|(_, proto, pk)| {
                        if proto == "wg" {
                            r.wg.contains_key(pk)
                        } else {
                            r.awg.contains_key(pk)
                        }
                    })
                    .count();
                if have == want {
                    "synced"
                } else {
                    "mismatch"
                }
            }
        };
        if ok {
            db_log(
                app,
                "UPDATE nodes SET online=1, last_sync=?1, sync_state=?2 WHERE id=?3",
                &[&now(), &state, &n.id],
            );
        } else {
            db_log(
                app,
                "UPDATE nodes SET online=0, sync_state=?1 WHERE id=?2",
                &[&state, &n.id],
            );
        }
        if !local && ok {
            // the server's info (CPU, memory, its network counters) is read beside the round, not in it: a
            // slow server must not hold the round, or a user who just ran out of data keeps going until it ends
            // (one read per server at a time)
            if let Some(reading) = Reading::start(&n.id) {
                let (a, n2) = (app.clone(), n.clone());
                tokio::spawn(async move {
                    // the mark goes when the task ends, however it ends
                    let _reading = reading;
                    if let Some(info) = remote_info(&a, &n2.address, &n2.token, n2.insecure).await {
                        crate::srvtraffic::note(&a, &format!("n:{}", n2.id), &info["stats"]["net"]);
                        db_log(
                            &a,
                            "UPDATE nodes SET info=?1 WHERE id=?2",
                            &[&info.to_string(), &n2.id],
                        );
                    }
                });
            }
        }
        let Ok(resp) = resp else {
            crate::live::set_vpn(&n.id, &n.name, vec![]);
            continue;
        };
        let before = add_bytes.clone();
        // who is connected here right now, and with which protocol (for the panel)
        let mut here: Vec<(i64, String)> = vec![];
        // the node's own clock: its handshake and address times are by it (an older node sends none)
        let node_now = if resp.now > 0 { resp.now } else { now() };
        let skew = now() - node_now;
        // keys taken off this round: their last traffic still counts
        let mine: HashSet<&str> = map.iter().map(|x| x.2.as_str()).collect();
        count_taken_off(app, &n.id, &resp, &mine, &mut add_bytes, &mut peer_writes);

        for (uid, proto, pubk) in map {
            let stats = if proto == "wg" { &resp.wg } else { &resp.awg };
            let Some(st) = stats.get(&pubk) else { continue };
            let mut moved = 0;
            if let Some(p) = app.db.peer(uid, &n.id, &proto) {
                moved = peer_delta(st.rx, st.tx, p.rx, p.tx);
                add_to(&mut add_bytes, uid, moved);
                peer_writes.push(PeerWrite {
                    uid,
                    node: n.id.clone(),
                    proto: proto.clone(),
                    rx: st.rx.max(0),
                    tx: st.tx.max(0),
                });
            }
            if st.handshake > 0
                && node_now - st.handshake < 180
                && live_peer(uid, &n.id, &proto, moved, now())
            {
                here.push((uid, proto.clone()));
                // one config on several devices: its address keeps changing between them (a phone that
                // changes network changes it once)
                let t = node_now;
                let active: Vec<String> = st
                    .eps
                    .iter()
                    .filter(|e| t - e.last < 30)
                    .map(|e| e.at.clone())
                    .collect();
                let devices = if st.flips >= 3 && active.len() >= 2 {
                    active.len() as i64
                } else {
                    1
                };
                if devices > 1 {
                    eps.insert((uid, n.id.clone(), proto.clone()), active);
                }
                units.push((uid, n.id.clone(), proto.clone(), devices));
                *online.entry(uid).or_default() += devices;
                let e = seen.entry(uid).or_default();
                *e = (*e).max(st.handshake + skew);
            }
        }
        count_hy2(&resp, &by_name, &mut add_bytes);
        // data each user moved here this round, per protocol (a session that never moved data is a ping)
        let moved = |name: &String| -> i64 {
            resp.hy2
                .get(name)
                .map(|(rx, tx)| rx.max(&0).saturating_add(*tx.max(&0)))
                .unwrap_or(0)
        };
        for (name, c) in resp.hy2_online.iter() {
            if let Some(uid) = by_name.get(name) {
                if *c > 0 && live_session(*uid, &n.id, "hy2", moved(name)) {
                    here.push((*uid, "hy2".to_string()));
                    units.push((*uid, n.id.clone(), "hy2".to_string(), *c));
                    *online.entry(*uid).or_default() += c;
                    seen.insert(*uid, now());
                }
            }
        }
        // sessions that ended here are forgotten (a new one has to move data again to count)
        let open_now: HashSet<(String, &str)> = resp
            .hy2_online
            .iter()
            .filter(|x| *x.1 > 0)
            .map(|x| (x.0.clone(), "hy2"))
            .collect();
        forget_sessions(&n.id, |uid, proto| {
            users
                .iter()
                .find(|u| u.id == uid)
                .is_some_and(|u| open_now.contains(&(u.username.clone(), proto)))
        });
        note_sources(&n.name, &here, &before, &add_bytes, &mut by_src);
        crate::live::set_vpn(&n.id, &n.name, here);
        answered.insert(n.id.clone());
    }
    let limit_on = app.db.get("conn_limit_on") != "0";
    let max: HashMap<i64, i64> = users
        .iter()
        .map(|u| {
            (
                u.id,
                if limit_on && u.active() {
                    u.max_conn
                } else {
                    0
                },
            )
        })
        .collect();
    // Xray counts like the others (its servers report every 5 seconds)
    let (xu, xe, xa) = crate::xray::panel::live_units(now());
    // … and in the account's «connections» too (they were only used for the limit: an Xray user showed 0)
    for (uid, _, _, devices) in &xu {
        *online.entry(*uid).or_default() += devices;
        seen.insert(*uid, now());
    }
    units.extend(xu);
    eps.extend(xe);
    answered.extend(xa);
    // what the panel shows as «connected now» is what was counted here
    crate::live::set_others(&units);
    let changed = {
        let mut l = limits().lock().unwrap_or_else(|e| e.into_inner());
        // a server switched off or removed: what it had goes at once (Xray servers by their reports)
        l.keep_nodes(|n| n.starts_with("x:") || enabled.contains(n));
        l.round(&units, &eps, &answered, &max, now())
    };
    if changed {
        // a connection was shut or let in again: the servers get it now, not in 30 seconds
        crate::api::spawn_sync(app);
    }

    // a user whose data ran out in this round is taken off every server now, not in the next round
    // (30 seconds of a fast download is hundreds of megabytes)
    let ran_out = users.iter().any(|u| {
        let add = add_bytes.get(&u.id).copied().unwrap_or(0);
        u.active()
            && add > 0
            && !User {
                used_bytes: u.used_bytes + add,
                ..u.clone()
            }
            .active()
    });
    if ran_out {
        crate::api::spawn_sync(app);
    }
    // a user who has data and time again (renewed, reset) starts with a clean «after the limit»
    {
        let _one = after_limit_lock();
        let al = app.db.get("after_limit");
        if al.len() > 2 {
            if let Ok(serde_json::Value::Object(mut m)) =
                serde_json::from_str::<serde_json::Value>(&al)
            {
                let n = m.len();
                m.retain(|k, _| users.iter().any(|u| u.id.to_string() == *k && !u.active()));
                if m.len() != n {
                    app.db
                        .set("after_limit", &serde_json::Value::Object(m).to_string());
                }
            }
        }
    }
    let mut user_writes: Vec<(i64, i64, i64, i64)> = vec![];
    for u in &users {
        let add = add_bytes.get(&u.id).copied().unwrap_or(0);
        if add > 0 && !u.active() {
            for (src, b) in by_src.get(&u.id).cloned().unwrap_or_default() {
                note_after_limit(app, u, &src, b);
            }
        }
        let on = online.get(&u.id).copied().unwrap_or(0);
        let last = seen
            .get(&u.id)
            .copied()
            .unwrap_or(u.last_seen)
            .max(u.last_seen);
        if add > 0 || on != u.online || last != u.last_seen {
            user_writes.push((u.id, add, on, last));
        }
    }
    if let Err(e) = save_round(app, &peer_writes, &user_writes) {
        // nothing of it was saved: the peers keep their old counters, so the next round counts these bytes again
        eprintln!("sync: the round's traffic was not saved: {}", e);
    }
}

/// A peer's new counters, as the node reported them
struct PeerWrite {
    uid: i64,
    node: String,
    proto: String,
    rx: i64,
    tx: i64,
}

/// The peers' counters and the users' traffic (id, bytes added, online, last seen) of one round, all or nothing
fn save_round(
    app: &App,
    peers: &[PeerWrite],
    users: &[(i64, i64, i64, i64)],
) -> Result<(), String> {
    if peers.is_empty() && users.is_empty() {
        return Ok(());
    }
    app.db.immediate(|c| {
        for p in peers {
            c.execute("UPDATE peers SET rx=?1, tx=?2 WHERE user_id=?3 AND node_id=?4 AND proto=?5", rusqlite::params![p.rx, p.tx, p.uid, p.node, p.proto])
                .map_err(|e| e.to_string())?;
        }
        for (id, add, on, last) in users {
            c.execute("UPDATE users SET used_bytes=MIN(used_bytes+?1, 9223372036854775807), online=?2, last_seen=?3 WHERE id=?4", rusqlite::params![add, on, last, id])
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    })
}

/// A write whose failure is logged (node state and info: the next round writes them again)
fn db_log(app: &App, sql: &str, p: &[&dyn rusqlite::ToSql]) {
    if let Err(e) = app.db.exec(sql, p) {
        eprintln!(
            "sync: {}: {}",
            sql.split_whitespace().take(3).collect::<Vec<_>>().join(" "),
            e
        );
    }
}

/// Bytes a peer moved since the counters the panel kept. A node's counters start again from 0 (a reboot, the
/// key put back); a negative counter from a broken node is nothing, and the sum never wraps.
fn peer_delta(rx: i64, tx: i64, prev_rx: i64, prev_tx: i64) -> i64 {
    let total = rx.max(0).saturating_add(tx.max(0));
    let prev = prev_rx.max(0).saturating_add(prev_tx.max(0));
    if total >= prev {
        total - prev
    } else {
        total
    }
}

fn add_to(m: &mut HashMap<i64, i64>, uid: i64, b: i64) {
    if b > 0 {
        let e = m.entry(uid).or_default();
        *e = e.saturating_add(b);
    }
}

/// Traffic of the keys a node reports that are not (or no longer) given to it: taken off this round, their last
/// counters still count
fn count_taken_off(
    app: &App,
    node: &str,
    resp: &SyncResp,
    mine: &HashSet<&str>,
    add: &mut HashMap<i64, i64>,
    writes: &mut Vec<PeerWrite>,
) {
    for (proto, stats) in [("wg", &resp.wg), ("awg", &resp.awg)] {
        for (pk, st) in stats.iter().filter(|(k, _)| !mine.contains(k.as_str())) {
            let row: Result<Option<(i64, i64, i64)>, rusqlite::Error> = app.db.with(|c| {
                rusqlite::OptionalExtension::optional(c.query_row(
                    "SELECT user_id,rx,tx FROM peers WHERE node_id=?1 AND proto=?2 AND pubkey=?3",
                    rusqlite::params![node, proto, pk],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                ))
            });
            let (uid, prx, ptx) = match row {
                Ok(Some(x)) => x,
                Ok(None) => continue,
                Err(e) => {
                    eprintln!("sync: a peer of {} could not be read: {}", node, e);
                    continue;
                }
            };
            let delta = peer_delta(st.rx, st.tx, prx, ptx);
            if delta > 0 {
                add_to(add, uid, delta);
                writes.push(PeerWrite {
                    uid,
                    node: node.to_string(),
                    proto: proto.to_string(),
                    rx: st.rx.max(0),
                    tx: st.tx.max(0),
                });
            }
        }
    }
}

/// Hysteria2 traffic of a round (the server reports what moved since the last one)
fn count_hy2(resp: &SyncResp, by_name: &HashMap<String, i64>, add: &mut HashMap<i64, i64>) {
    for (name, (rx, tx)) in resp.hy2.iter() {
        if let Some(uid) = by_name.get(name) {
            add_to(add, *uid, (*rx).max(0).saturating_add((*tx).max(0)));
        }
    }
}

/// Where the bytes a node added this round came from ("server · protocols"), for «after the limit»
fn note_sources(
    node: &str,
    here: &[(i64, String)],
    before: &HashMap<i64, i64>,
    add: &HashMap<i64, i64>,
    by_src: &mut HashMap<i64, Vec<(String, i64)>>,
) {
    for (uid, b) in add.iter() {
        let d = b.saturating_sub(before.get(uid).copied().unwrap_or(0));
        if d > 0 {
            let protos: Vec<&str> = here
                .iter()
                .filter(|x| x.0 == *uid)
                .map(|x| x.1.as_str())
                .collect();
            by_src.entry(*uid).or_default().push((
                format!(
                    "{} · {}",
                    node,
                    if protos.is_empty() {
                        "?".to_string()
                    } else {
                        protos.join("+")
                    }
                ),
                d,
            ));
        }
    }
}

/// A server whose info is being read beside the round; one read per server at a time. The mark goes when this
/// is dropped (also when the task reading it panics, which before left the server never read again).
struct Reading(String);

impl Reading {
    fn set() -> std::sync::MutexGuard<'static, HashSet<String>> {
        static READING: std::sync::OnceLock<Mutex<HashSet<String>>> = std::sync::OnceLock::new();
        READING
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn start(id: &str) -> Option<Reading> {
        Self::set()
            .insert(id.to_string())
            .then(|| Reading(id.to_string()))
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        Self::set().remove(&self.0);
    }
}

/// `after_limit` is read, changed and written back by the round, the DNS counters and the panel: one at a time
fn after_limit_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

/// Data a user moved while already out of data, out of time or switched off (it should be close to
/// nothing: the last seconds before the servers took them off). Kept per user and source in
/// `after_limit` (the user's window in the panel shows it) and logged, so a server or protocol that
/// does not take such a user off is seen at once.
pub fn note_after_limit(app: &App, u: &User, src: &str, bytes: i64) {
    if bytes <= 0 {
        return;
    }
    let _one = after_limit_lock();
    let mut all: serde_json::Value =
        serde_json::from_str(&app.db.get("after_limit")).unwrap_or(serde_json::json!({}));
    if !all.is_object() {
        all = serde_json::json!({});
    }
    let k = u.id.to_string();
    let e = &mut all[&k];
    if !e.is_object() {
        *e = serde_json::json!({ "src": {} });
    }
    let was = e["src"][src].as_i64().unwrap_or(0);
    e["src"][src] = serde_json::json!(was.saturating_add(bytes));
    e["last"] = serde_json::json!(now());
    // only the users that still exist, at most 500
    if let Some(m) = all.as_object_mut() {
        if m.len() > 500 {
            let mut v: Vec<(String, i64)> = m
                .iter()
                .map(|(k, v)| (k.clone(), v["last"].as_i64().unwrap_or(0)))
                .collect();
            v.sort_by_key(|x| x.1);
            for (k, _) in v.iter().take(m.len() - 500) {
                m.remove(k);
            }
        }
    }
    app.db.set("after_limit", &all.to_string());
    eprintln!(
        "traffic after the limit: user {} ({}) moved {} bytes on {}",
        u.id, u.username, bytes, src
    );
}

/// What a user moved after the limit, by source: { "src": { "<server · protocol>": bytes }, "last": time }
pub fn after_limit_of(app: &App, uid: i64) -> serde_json::Value {
    let all: serde_json::Value =
        serde_json::from_str(&app.db.get("after_limit")).unwrap_or(serde_json::json!({}));
    all[uid.to_string()].clone()
}

/// Why a request to a node failed. A certificate pin mismatch is logged and says how to reset it
/// (otherwise the node would only show as offline).
pub fn node_err(addr: &str, e: &reqwest::Error) -> String {
    match crate::pin::mismatch_of(e) {
        Some(m) => {
            eprintln!("node {}: {}", addr, m);
            format!("{} (if the node was reinstalled: run its join command again, or remove the node and add it again)", m)
        }
        None => crate::pin::error_text(e),
    }
}

/// How long a sync or info request to a server may take
const SYNC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45);
/// … and to a switched-off server (it only gets its empty user list)
const OFF_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// The first version whose node agent takes only signed requests (`sign`)
pub const SIGN_FROM: &str = "3.65.0";

/// Whether node `n` may still be from before signed requests: it reported a version older than 3.65. Only
/// such a node may get the bare token, and only after it refused the signed request. 3.69: never again once
/// it took a signed request or signed an answer (`NodeSig`, kept in the database: a restart of the panel or a
/// version that reads wrong cannot reopen the fallback). 3.85: a node that never reported a version (just
/// added, its info lost) is not taken for an old one: every install since 3.65 takes signed requests.
fn node_legacy(app: &App, n: &Node) -> bool {
    if [n.id.as_str(), n.address.as_str()]
        .iter()
        .any(|k| node_sig(app, k).known())
    {
        return false;
    }
    let v = serde_json::from_str::<Value>(&n.info)
        .ok()
        .and_then(|i| i["version"].as_str().map(|s| s.to_string()))
        .unwrap_or_default();
    legacy_version(&v)
}

/// A reported agent version from before signed requests (an empty one is not)
fn legacy_version(v: &str) -> bool {
    !v.trim().is_empty() && crate::admin::newer(SIGN_FROM, v.trim())
}

/// 3.69: what the panel learned about a node's signing, kept per node id and per address (`node_sig` setting,
/// sealed): it took a signed request (`signed`: no bare token ever again), it signs its answers (`replies`:
/// an unsigned or wrongly signed answer is refused from then on)
#[derive(serde::Serialize, serde::Deserialize, Default, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct NodeSig {
    pub signed: bool,
    pub replies: bool,
}

impl NodeSig {
    /// The node showed it is from 3.65 on (it took a signed request or signed an answer)
    pub fn known(self) -> bool {
        self.signed || self.replies
    }
}

static NODE_SIG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Every node's ratchet. A setting that does not read is an error, never «nothing learned yet».
fn node_sigs(app: &App) -> Result<HashMap<String, NodeSig>, String> {
    let raw = app.db.get("node_sig");
    if raw.trim().is_empty() {
        return Ok(HashMap::new());
    }
    serde_json::from_str(&raw).map_err(|e| format!("the node_sig setting does not read: {}", e))
}

/// A node's ratchet. 3.85: when the setting does not read, every node counts as signing both ways (no bare
/// token, no unsigned answer) rather than as a node from before.
pub fn node_sig(app: &App, key: &str) -> NodeSig {
    match node_sigs(app) {
        Ok(m) => m.get(key).copied().unwrap_or_default(),
        Err(e) => {
            eprintln!("{}: every node is held to signed requests and answers", e);
            NodeSig {
                signed: true,
                replies: true,
            }
        }
    }
}

/// Moves a node's ratchet forward (never back)
fn raise_node_sig(app: &App, key: &str, signed: bool, replies: bool) {
    let _g = NODE_SIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut m = match node_sigs(app) {
        Ok(m) => m,
        Err(e) => {
            // never written over: the other nodes' ratchets are in there
            eprintln!("{}: not changed", e);
            return;
        }
    };
    let cur = m.get(key).copied().unwrap_or_default();
    let next = NodeSig {
        signed: cur.signed || signed,
        replies: cur.replies || replies,
    };
    if next != cur {
        m.insert(key.to_string(), next);
        app.db
            .set("node_sig", &serde_json::to_string(&m).unwrap_or_default());
    }
}

/// A node was deleted or re-joined (a reinstall starts from nothing): its ratchet goes with it
pub fn forget_node_sig(app: &App, keys: &[&str]) {
    let _g = NODE_SIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut m = match node_sigs(app) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{}: not changed", e);
            return;
        }
    };
    let before = m.len();
    m.retain(|k, _| !keys.contains(&k.as_str()));
    if m.len() != before {
        app.db
            .set("node_sig", &serde_json::to_string(&m).unwrap_or_default());
    }
}

/// A node's answer, read whole and checked (3.69): (status, body)
pub struct NodeAnswer {
    pub status: reqwest::StatusCode,
    pub body: bytes::Bytes,
}

impl NodeAnswer {
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T, String> {
        serde_json::from_slice(&self.body).map_err(|e| e.to_string())
    }
}

/// A request to a node's agent, signed with its token (3.65): the token itself is not sent. A node that
/// may be from before (`legacy`) and refuses it (401) gets the same request once more with the bare
/// token, as before; a node known to be newer never sees the token. One client per node (kept-alive
/// connections are reused round after round).
#[allow(clippy::too_many_arguments)]
async fn node_call(
    app: &App,
    key: &str,
    addr: &str,
    token: &str,
    insecure: bool,
    method: reqwest::Method,
    path: &str,
    body: Option<Vec<u8>>,
    timeout: std::time::Duration,
    legacy: bool,
) -> Result<NodeAnswer, String> {
    let c = app.node_client(key, insecure);
    let url = format!("{}{}", addr.trim_end_matches('/'), path);
    // 3.85.2: over plain http a body is sealed (only for a node that said it opens sealed bodies), and so is its answer
    let seal = body.is_some() && plain_http(addr) && node_seals(app, key);
    let build = |bare: bool| -> Result<(reqwest::RequestBuilder, String), String> {
        let raw = body.clone().unwrap_or_default();
        let mut rb = c.request(method.clone(), &url).timeout(timeout);
        if seal && !bare {
            let nonce = crate::sign::new_nonce();
            let sealed = crate::sign::seal_body(token, crate::sign::Way::Request, &nonce, &raw)
                .ok_or_else(|| format!("{}: the request could not be sealed", addr))?;
            let hs = crate::sign::headers_with(token, &nonce, method.as_str(), path, &sealed);
            rb = rb
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .header(crate::sign::ENC, crate::sign::ENC_V1)
                .body(sealed);
            return Ok((hs.into_iter().fold(rb, |rb, (k, v)| rb.header(k, v)), nonce));
        }
        if body.is_some() {
            rb = rb
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(raw.clone());
        }
        let (mut rb, nonce) = crate::sign::sign_nonce(rb, token, method.as_str(), path, &raw);
        if bare {
            rb = rb.header("X-Node-Token", token);
        }
        Ok((rb, nonce))
    };
    let (rb, nonce) = build(false)?;
    let r = rb.send().await.map_err(|e| node_err(addr, &e))?;
    let keys = [key, addr];
    // 3.85: only an unsigned refusal from a node that never signed may lead to the bare token (a signed 401 is
    // a real node saying no; a node that ever signed is never asked the old way, whatever `legacy` says)
    let fallback = legacy
        && !crate::sign::reply_signed(r.headers())
        && !keys.iter().any(|k| node_sig(app, k).known());
    if r.status() == reqwest::StatusCode::UNAUTHORIZED && fallback {
        // a node from before 3.65: the bare token as before (its answer is not signed either)
        let (rb, _) = build(true)?;
        let r = rb.send().await.map_err(|e| node_err(addr, &e))?;
        let status = r.status();
        let body = r.bytes().await.map_err(|e| node_err(addr, &e))?;
        return Ok(NodeAnswer { status, body });
    }
    let status = r.status();
    let h = r.headers().clone();
    let body = r.bytes().await.map_err(|e| node_err(addr, &e))?;
    // 3.69: the node's answer, signed and bound to this request (a node from 3.69 on): a changed or replayed one is
    // refused; once a node signed, an unsigned answer is refused too
    if crate::sign::reply_signed(&h) {
        crate::sign::verify_reply(
            token,
            &nonce,
            &h,
            status.as_u16(),
            &body,
            crate::util::now(),
        )
        .map_err(|r| format!("{}: the answer {}", addr, r.text()))?;
        for k in keys {
            raise_node_sig(app, k, status.is_success(), true);
        }
        if seal {
            if h.get(crate::sign::ENC).and_then(|v| v.to_str().ok()) != Some(crate::sign::ENC_V1) {
                return Err(format!("{}: the answer is not sealed", addr));
            }
            let plain = crate::sign::open_body(token, crate::sign::Way::Reply, &nonce, &body)
                .ok_or_else(|| format!("{}: the sealed answer does not open", addr))?;
            return Ok(NodeAnswer {
                status,
                body: bytes::Bytes::from(plain),
            });
        }
    } else if seal {
        return Err(format!(
            "{}: the answer to a sealed request is not signed: refused",
            addr
        ));
    } else if keys.iter().any(|k| node_sig(app, k).replies) {
        return Err(format!(
            "{}: the answer is not signed (this node signed before): refused",
            addr
        ));
    } else if status.is_success() {
        // a node of 3.65 – 3.68: it took the signed request; the bare token never goes to it again
        for k in keys {
            raise_node_sig(app, k, true, false);
        }
    }
    Ok(NodeAnswer { status, body })
}

/// A node address over plain http (no TLS)
fn plain_http(addr: &str) -> bool {
    addr.trim()
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
}

/// Whether the node known under `key` said it opens sealed bodies (`seal` in its info, agents from 3.85.2 on)
fn node_seals(app: &App, key: &str) -> bool {
    app.db
        .node(key)
        .is_some_and(|n| crate::api::node_info(&n)["seal"].as_bool() == Some(true))
}

async fn remote_sync(app: &App, n: &Node, req: &SyncReq) -> Result<SyncResp, String> {
    // a sync answers within seconds; the self-signed client's long timeout is for updates
    let body = serde_json::to_vec(req).map_err(|e| e.to_string())?;
    let r = node_call(
        app,
        &n.id,
        &n.address,
        &n.token,
        n.insecure,
        reqwest::Method::POST,
        "/agent/sync",
        Some(body),
        SYNC_TIMEOUT,
        node_legacy(app, n),
    )
    .await?;
    if !r.status.is_success() {
        return Err(format!("the node answered {}", r.status));
    }
    r.json::<SyncResp>()
}

/// Nodes that were just told to update restart onto the new program: their info (and so the version the
/// panel shows) is read again every few seconds until they report `want`, not only at the next sync round.
pub fn refresh_after_update(app: &Arc<App>, mut nodes: Vec<Node>, want: &str) {
    if nodes.is_empty() {
        return;
    }
    let (a, want) = (app.clone(), want.to_string());
    tokio::spawn(async move {
        for _ in 0..15 {
            tokio::time::sleep(std::time::Duration::from_secs(6)).await;
            let mut left = vec![];
            for n in nodes {
                match remote_info(&a, &n.address, &n.token, n.insecure).await {
                    Some(info) => {
                        db_log(
                            &a,
                            "UPDATE nodes SET info=?1, online=1 WHERE id=?2",
                            &[&info.to_string(), &n.id],
                        );
                        if !want.is_empty() && info["version"].as_str() != Some(want.as_str()) {
                            left.push(n);
                        }
                    }
                    None => left.push(n),
                }
            }
            if left.is_empty() {
                break;
            }
            nodes = left;
        }
    });
}

pub async fn remote_info(app: &App, addr: &str, token: &str, insecure: bool) -> Option<Value> {
    remote_info_res(app, addr, token, insecure).await.ok()
}

/// `remote_info` with the reason it failed
pub async fn remote_info_res(
    app: &App,
    addr: &str,
    token: &str,
    insecure: bool,
) -> Result<Value, String> {
    probe_info(app, addr, addr, token, insecure).await
}

/// `remote_info_res` with its certificate pin and signing state kept under `key` (a joining node is first
/// asked under a one-off key, so the pins of a node already known are not touched before it answered)
pub async fn probe_info(
    app: &App,
    key: &str,
    addr: &str,
    token: &str,
    insecure: bool,
) -> Result<Value, String> {
    // keyed by address: for a node being added this is also the TOFU first contact. A node the panel
    // already knows as newer never gets the bare token; one being added may still be from before.
    let legacy = !node_sig(app, addr).signed
        && app
            .db
            .nodes()
            .into_iter()
            .find(|n| n.address.trim_end_matches('/') == addr.trim_end_matches('/'))
            .is_some_and(|n| node_legacy(app, &n));
    let r = node_call(
        app,
        key,
        addr,
        token,
        insecure,
        reqwest::Method::GET,
        "/agent/info",
        None,
        SYNC_TIMEOUT,
        legacy,
    )
    .await?;
    if !r.status.is_success() {
        return Err(format!("the node answered {}", r.status));
    }
    r.json::<Value>().map(|v| clean_info(v, 0))
}

/// The deepest a node's info may nest, and the longest text it may hold (a real one is a few levels and short)
const INFO_DEPTH: usize = 8;
const INFO_TEXT_MAX: usize = 4096;

/// 3.85.2: a node's info is the node's word, and the admin page shows parts of it (its version, its services).
/// A node that was taken over must not be able to put markup into the admin's page: every text loses the
/// characters that open a tag or an attribute (`<`, `>`, quotes, backtick) and control characters, and is cut
/// to a sane length; nesting deeper than any real info is dropped.
pub fn clean_info(v: Value, depth: usize) -> Value {
    match v {
        Value::String(s) => Value::String(
            s.chars()
                .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '"' | '\'' | '`'))
                .take(INFO_TEXT_MAX)
                .collect(),
        ),
        Value::Array(a) if depth < INFO_DEPTH => {
            Value::Array(a.into_iter().map(|x| clean_info(x, depth + 1)).collect())
        }
        Value::Object(o) if depth < INFO_DEPTH => Value::Object(
            o.into_iter()
                .map(|(k, x)| {
                    (
                        k.chars()
                            .filter(|c| {
                                c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')
                            })
                            .take(64)
                            .collect::<String>(),
                        clean_info(x, depth + 1),
                    )
                })
                .collect(),
        ),
        Value::Array(_) | Value::Object(_) => Value::Null,
        other => other,
    }
}

pub async fn remote_post(app: &App, n: &Node, path: &str) -> Option<Value> {
    let r = node_call(
        app,
        &n.id,
        &n.address,
        &n.token,
        n.insecure,
        reqwest::Method::POST,
        path,
        None,
        std::time::Duration::from_secs(120),
        node_legacy(app, n),
    )
    .await;
    answer_of(n, path, r)
}

/// `remote_post` / `remote_post_json` for a server that was deleted from the panel: the same call, but a server that is
/// gone does not fill the log (the caller decides what a failure means: `api::spawn_node_removal` notes it once)
pub async fn remote_call_quiet(
    app: &App,
    n: &Node,
    path: &str,
    body: Option<&Value>,
) -> Result<Value, String> {
    let raw = match body {
        Some(b) => Some(serde_json::to_vec(b).map_err(|e| e.to_string())?),
        None => None,
    };
    let wait = std::time::Duration::from_secs(if body.is_some() { 60 } else { 120 });
    let r = node_call(
        app,
        &n.id,
        &n.address,
        &n.token,
        n.insecure,
        reqwest::Method::POST,
        path,
        raw,
        wait,
        node_legacy(app, n),
    )
    .await
    .map_err(|e| e.to_string())?;
    if !r.status.is_success() {
        return Err(format!("the node answered {}", r.status));
    }
    r.json::<Value>().map_err(|e| e.to_string())
}

/// 3.85: a node's answer counts only with a success status (an error page that happened to be JSON was taken as
/// the result)
fn answer_of(n: &Node, path: &str, r: Result<NodeAnswer, String>) -> Option<Value> {
    match r {
        Ok(r) if !r.status.is_success() => {
            eprintln!("node {}: {} answered {}", n.name, path, r.status);
            None
        }
        Ok(r) => r
            .json::<Value>()
            .map_err(|e| eprintln!("node {}: {} answered: {}", n.name, path, e))
            .ok(),
        Err(e) => {
            eprintln!("node {}: {}: {}", n.name, path, e);
            None
        }
    }
}

pub async fn remote_post_json(app: &App, n: &Node, path: &str, body: &Value) -> Option<Value> {
    let raw = serde_json::to_vec(body).ok()?;
    let r = node_call(
        app,
        &n.id,
        &n.address,
        &n.token,
        n.insecure,
        reqwest::Method::POST,
        path,
        Some(raw),
        std::time::Duration::from_secs(60),
        node_legacy(app, n),
    )
    .await;
    answer_of(n, path, r)
}

/// Forever loop
pub async fn run(app: Arc<App>) {
    loop {
        // a panel being moved leaves the servers alone: the new panel takes over from the backup
        if crate::migrate::frozen() {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            continue;
        }
        sync_all(&app).await;
        let busy = limits().lock().unwrap_or_else(|e| e.into_inner()).busy();
        tokio::time::sleep(std::time::Duration::from_secs(if busy { 10 } else { 30 })).await;
    }
}

#[cfg(test)]
mod live_tests {
    use super::{live_peer, Limits};
    use std::collections::{HashMap, HashSet};

    fn u(user: i64, node: &str, proto: &str) -> (i64, String, String, i64) {
        (user, node.to_string(), proto.to_string(), 1)
    }

    impl Limits {
        fn round_t(
            &mut self,
            units: &[(i64, String, String, i64)],
            answered: &HashSet<String>,
            max: &HashMap<i64, i64>,
            now: i64,
        ) -> bool {
            self.round(units, &HashMap::new(), answered, max, now)
        }
    }

    #[test]
    fn one_config_on_two_phones_is_two_connections() {
        let mut l = Limits::default();
        let max: HashMap<i64, i64> = [(1, 1), (2, 2)].into_iter().collect();
        let eps: HashMap<(i64, String, String), Vec<String>> = [
            (
                (1, "de".to_string(), "wg".to_string()),
                vec!["1.1.1.1:1000".to_string(), "2.2.2.2:2000".to_string()],
            ),
            (
                (2, "de".to_string(), "wg".to_string()),
                vec!["3.3.3.3:1".to_string(), "4.4.4.4:2".to_string()],
            ),
        ]
        .into_iter()
        .collect();
        let two = |u: i64| (u, "de".to_string(), "wg".to_string(), 2);
        assert!(l.round(&[two(1), two(2)], &eps, &nodes(), &max, 1000));
        // one-connection account: the newer phone is dropped by its address, the first keeps working
        assert_eq!(l.blocks_on("de"), vec!["wg 2.2.2.2:2000".to_string()]);
        // two-connection account: both phones work
        assert!(!l
            .blocks_on("de")
            .iter()
            .any(|x| x.contains("3.3.3.3") || x.contains("4.4.4.4")));
        // the dropped phone is out of sight now: it stays dropped while the first is connected
        l.round(&[u(1, "de", "wg"), two(2)], &eps, &nodes(), &max, 1030);
        assert_eq!(l.blocks_on("de"), vec!["wg 2.2.2.2:2000".to_string()]);
        // the first phone disconnects: the other may connect
        l.round(&[two(2)], &eps, &nodes(), &max, 1060);
        assert!(l.blocks_on("de").is_empty());
    }

    #[test]
    fn one_xray_config_on_two_phones_is_two_connections() {
        let mut l = Limits::default();
        let max: HashMap<i64, i64> = [(1, 1)].into_iter().collect();
        let key = (1, "x:ir".to_string(), "xray".to_string());
        let eps: HashMap<(i64, String, String), Vec<String>> = [(
            key.clone(),
            vec!["5.5.5.5".to_string(), "6.6.6.6".to_string()],
        )]
        .into_iter()
        .collect();
        let nodes: HashSet<String> = ["x:ir".to_string()].into_iter().collect();
        l.round(
            &[(1, "x:ir".to_string(), "xray".to_string(), 2)],
            &eps,
            &nodes,
            &max,
            1000,
        );
        assert_eq!(
            l.dropped_on("x:ir", "xray"),
            vec![(1, "6.6.6.6".to_string())]
        );
        // 3.77.3: one phone behind a carrier's NAT (many addresses of one pool) is one device: nothing dropped
        let mut l2 = Limits::default();
        let pool: Vec<String> = (1..=11).map(|i| format!("5.120.{}.{}", i, i * 7)).collect();
        assert_eq!(crate::xray::panel::device_nets(&pool), 1);
        let eps2: HashMap<(i64, String, String), Vec<String>> =
            [(key.clone(), pool.clone())].into_iter().collect();
        l2.round(
            &[(1, "x:ir".to_string(), "xray".to_string(), 1)],
            &eps2,
            &nodes,
            &max,
            1000,
        );
        assert!(l2.dropped_on("x:ir", "xray").is_empty());
        // two networks on a one-device plan: every address of the second network goes, the first stays whole
        let mut both = pool.clone();
        both.extend(["31.7.1.1".to_string(), "31.7.200.9".to_string()]);
        let eps3: HashMap<(i64, String, String), Vec<String>> =
            [(key.clone(), both)].into_iter().collect();
        let mut l3 = Limits::default();
        l3.round(
            &[(1, "x:ir".to_string(), "xray".to_string(), 2)],
            &eps3,
            &nodes,
            &max,
            1000,
        );
        assert_eq!(
            l3.dropped_on("x:ir", "xray"),
            vec![(1, "31.7.1.1".to_string()), (1, "31.7.200.9".to_string())]
        );
        assert!(
            l.is_dropped(1, "x:ir", "xray", "6.6.6.6")
                && !l.is_dropped(1, "x:ir", "xray", "5.5.5.5")
        );
        // Xray drops are not firewall rules
        assert!(l.blocks_on("x:ir").is_empty());
    }

    fn nodes() -> HashSet<String> {
        ["de", "tr"].iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_ping_handshake_is_not_a_connection() {
        // the apps' ping: one handshake (~240 bytes), then nothing
        assert!(!live_peer(-7, "n", "wg", 240, 1000));
        assert!(!live_peer(-7, "n", "wg", 0, 1030));
        // a real connection: data, then only keepalives
        assert!(live_peer(-8, "n", "wg", 50_000, 1000));
        // an extra round a second later sees nothing moved: still connected
        assert!(live_peer(-8, "n", "wg", 0, 1001));
        assert!(live_peer(-8, "n", "wg", 64, 1030));
        // a round between two keepalives of an idle phone moves nothing: still connected
        assert!(live_peer(-8, "n", "wg", 0, 1060));
        // disconnected: nothing moves for longer than LIVE_FOR
        assert!(live_peer(-8, "n", "wg", 0, 1030 + super::LIVE_FOR - 1));
        assert!(!live_peer(-8, "n", "wg", 0, 1030 + super::LIVE_FOR + 1));
    }

    #[test]
    fn a_session_that_moved_no_data_is_a_ping() {
        use super::{forget_sessions, live_session};
        assert!(!live_session(-9, "n", "hy2", 300));
        assert!(live_session(-9, "n", "hy2", 5000));
        // idle but still open on the server: still a connection
        assert!(live_session(-9, "n", "hy2", 0));
        forget_sessions("n", |_, _| false);
        assert!(!live_session(-9, "n", "hy2", 0));
    }

    #[test]
    fn a_one_connection_account_works_on_one_device_at_a_time() {
        let mut l = Limits::default();
        let max: HashMap<i64, i64> = [(1, 1)].into_iter().collect();
        // not connected: everything open
        l.round_t(&[], &nodes(), &max, 1000);
        assert!(!l.is_shut(1, "de", "wg") && !l.is_shut(1, "tr", "hy2"));
        // connected on Germany WireGuard: every other server and protocol is shut for this account
        assert!(l.round_t(&[u(1, "de", "wg")], &nodes(), &max, 1010));
        assert!(!l.is_shut(1, "de", "wg"));
        assert!(l.is_shut(1, "tr", "hy2") && l.is_shut(1, "tr", "wg") && l.is_shut(1, "de", "awg"));
        // the first device disconnects: everything opens, another device may connect
        assert!(l.round_t(&[], &nodes(), &max, 1060));
        assert!(!l.is_shut(1, "tr", "hy2"));
        // the other device connects: now the first one cannot come back elsewhere
        l.round_t(&[u(1, "tr", "hy2")], &nodes(), &max, 1090);
        assert!(l.is_shut(1, "de", "wg") && !l.is_shut(1, "tr", "hy2"));
    }

    #[test]
    fn if_two_got_in_at_once_the_newest_is_shut() {
        let mut l = Limits::default();
        let max: HashMap<i64, i64> = [(1, 1)].into_iter().collect();
        l.round_t(&[u(1, "de", "wg")], &nodes(), &max, 1000);
        l.round_t(&[u(1, "de", "wg"), u(1, "tr", "awg")], &nodes(), &max, 1030);
        assert!(!l.is_shut(1, "de", "wg") && l.is_shut(1, "tr", "awg"));
    }

    #[test]
    fn two_connections_allow_two_devices_and_no_third() {
        let mut l = Limits::default();
        let max: HashMap<i64, i64> = [(1, 2), (2, 0)].into_iter().collect();
        l.round_t(&[u(1, "de", "wg")], &nodes(), &max, 1000);
        assert!(!l.is_shut(1, "tr", "hy2"));
        l.round_t(
            &[
                u(1, "de", "wg"),
                u(1, "tr", "hy2"),
                u(2, "de", "wg"),
                u(2, "tr", "wg"),
            ],
            &nodes(),
            &max,
            1030,
        );
        assert!(!l.is_shut(1, "de", "wg") && !l.is_shut(1, "tr", "hy2"));
        assert!(l.is_shut(1, "tr", "wg") && l.is_shut(1, "de", "awg"));
        // no limit (0): never shut
        assert!(!l.is_shut(2, "de", "awg"));
    }

    #[test]
    fn a_node_that_does_not_answer_keeps_its_connection() {
        let mut l = Limits::default();
        let max: HashMap<i64, i64> = [(1, 1)].into_iter().collect();
        l.round_t(&[u(1, "de", "wg")], &nodes(), &max, 1000);
        let only_tr: HashSet<String> = ["tr".to_string()].into_iter().collect();
        l.round_t(&[], &only_tr, &max, 1030);
        assert!(l.is_shut(1, "tr", "wg") && !l.is_shut(1, "de", "wg"));
    }

    #[test]
    fn a_node_gone_for_good_lets_its_users_go_elsewhere() {
        let mut l = Limits::default();
        let max: HashMap<i64, i64> = [(1, 1)].into_iter().collect();
        let only_tr: HashSet<String> = ["tr".to_string()].into_iter().collect();
        l.round_t(&[u(1, "de", "wg")], &nodes(), &max, 1000);
        // silent for a while: still kept
        l.round_t(&[], &only_tr, &max, 1100);
        assert!(l.is_shut(1, "tr", "wg"));
        // silent past CARRY_FOR: dropped, the user may connect elsewhere
        l.round_t(&[], &only_tr, &max, 1130);
        assert!(!l.is_shut(1, "tr", "wg"));
        // a node switched off or removed goes at once
        let mut l = Limits::default();
        l.round_t(&[u(1, "de", "wg")], &nodes(), &max, 1000);
        l.keep_nodes(|n| n == "tr");
        l.round_t(&[], &only_tr, &max, 1010);
        assert!(!l.is_shut(1, "tr", "wg"));
    }

    #[test]
    fn two_devices_on_one_config_add_up() {
        let mut l = Limits::default();
        let max: HashMap<i64, i64> = [(1, 2), (2, 1)].into_iter().collect();
        l.round_t(
            &[
                u(1, "de", "awg"),
                u(1, "de", "awg"),
                u(2, "de", "awg"),
                u(2, "de", "awg"),
            ],
            &nodes(),
            &max,
            1000,
        );
        // a two-device account keeps both, and nothing else is open
        assert_eq!(l.allowed(1, "de", "awg"), Some(2));
        assert!(l.is_shut(1, "tr", "wg"));
        // a one-device account gets one place
        assert_eq!(l.allowed(2, "de", "awg"), Some(1));
    }

    #[test]
    fn an_idle_device_with_keepalives_counts() {
        // connected before the panel started, idle: only keepalives (about 100 bytes a round)
        assert!(!live_peer(-12, "n", "wg", 96, 1000));
        // an extra round a second later changes nothing
        assert!(!live_peer(-12, "n", "wg", 32, 1001));
        // the next round has keepalives again: a device
        assert!(live_peer(-12, "n", "wg", 96, 1031));
        assert!(live_peer(-12, "n", "wg", 96, 1062));
        // a ping that comes back minutes later is still one round of data
        assert!(!live_peer(-13, "n", "wg", 240, 1000));
        assert!(!live_peer(-13, "n", "wg", 240, 1300));
    }

    #[test]
    fn a_key_quiet_for_long_is_new_again() {
        assert!(live_peer(-11, "n", "wg", 50_000, 1000));
        // closed for minutes, then one ping handshake: not a device
        assert!(!live_peer(-11, "n", "wg", 240, 1300));
        assert!(!live_peer(-11, "n", "wg", 0, 1301));
    }

    #[test]
    fn hysteria_pings_and_logins_at_once() {
        use super::{hy2_devices, Grants, GRANT_FOR};
        // two sessions open, one moved data: one device; nothing seen moving (UDP only): every open one
        assert_eq!(hy2_devices(2, 1), 1);
        assert_eq!(hy2_devices(2, 0), 2);
        assert_eq!(hy2_devices(5, 0), 5);
        assert_eq!(hy2_devices(1, 3), 1);
        assert_eq!(hy2_devices(0, 0), 0);
        // a login just let in counts until Hysteria lists it
        let mut g = Grants::default();
        let t = std::time::Instant::now();
        assert_eq!(g.recent("a", t), 0);
        g.note("a", t);
        assert_eq!(g.recent("a", t), 1);
        assert_eq!(g.recent("b", t), 0);
        assert_eq!(g.recent("a", t + GRANT_FOR), 0);
    }
}

#[cfg(test)]
mod drain_tests {
    use std::collections::HashMap;
    use std::sync::{atomic::AtomicI64, Arc, Mutex};

    /// A drained server keeps the users it had, on every core, and takes no new one: not even one who
    /// opened the subscription (that made a key there, and a key was what «already there» meant)
    #[test]
    fn a_drained_server_takes_no_new_user() {
        let dir = std::env::temp_dir().join(format!("kanki-drain-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open(dir.join("kanki.db").to_str().unwrap());
        let app = Arc::new(crate::App {
            db,
            env: HashMap::new(),
            hy2_allowed: Mutex::new(HashMap::new()),
            limits: Mutex::new(HashMap::new()),
            reported: Mutex::new(HashMap::new()),
            login_fails: Mutex::new(HashMap::new()),
            sync_lock: tokio::sync::Mutex::new(()),
            bot_alive: AtomicI64::new(0),
            http: reqwest::Client::new(),
            http_insecure: reqwest::Client::new(),
            pin_clients: Mutex::new(HashMap::new()),
        });
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online,endpoint_mode,accept_all) VALUES('n1','DE','https://a','','t',1,'panel',1)", &[]).unwrap();
        let old = app
            .db
            .create_user("old", 0.0, 30, 1, "hy2", "", "", 0)
            .unwrap();
        app.db
            .exec("UPDATE nodes SET drain=1 WHERE id='n1'", &[])
            .unwrap();
        let n = app.db.node("n1").unwrap();
        app.db.drain_changed(&n);
        let new = app
            .db
            .create_user("new", 0.0, 30, 1, "hy2", "", "", 0)
            .unwrap();
        let named = app
            .db
            .create_user("named", 0.0, 30, 1, "hy2", "n1", "", 0)
            .unwrap();
        // the new one opens its subscription: the drained server is not in it
        assert!(crate::api::user_nodes(&app, &new)
            .iter()
            .all(|x| x.id != "n1"));
        assert!(crate::api::user_nodes(&app, &old)
            .iter()
            .any(|x| x.id == "n1"));
        let (req, _) = super::desired_for(&app, &app.db.users(), &n);
        let names: Vec<&String> = req.hy2.values().collect();
        assert!(
            names.contains(&&old.username)
                && names.contains(&&named.username)
                && !names.contains(&&new.username)
        );
        // its number goes to the next new user: no place on the drained server comes with it
        app.db.delete_user(old.id).unwrap();
        let again = app
            .db
            .create_user("again", 0.0, 30, 1, "hy2", "", "", 0)
            .unwrap();
        assert_eq!(again.id, old.id);
        assert!(crate::api::user_nodes(&app, &again)
            .iter()
            .all(|x| x.id != "n1"));
        // drain off: everyone again
        app.db
            .exec("UPDATE nodes SET drain=0 WHERE id='n1'", &[])
            .unwrap();
        let n = app.db.node("n1").unwrap();
        app.db.drain_changed(&n);
        let (req, _) = super::desired_for(&app, &app.db.users(), &n);
        assert!(req.hy2.values().any(|x| x == &new.username));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod after_limit_tests {
    #[test]
    fn notes_from_many_threads_at_once_are_all_kept() {
        let app = crate::test_app();
        let u = app
            .db
            .create_user("alrace", 0.5, 1, 1, "wg,xray", "", "", 0)
            .unwrap();
        let hs: Vec<_> = (0..8)
            .map(|i| {
                let (a, u) = (app.clone(), u.clone());
                std::thread::spawn(move || {
                    for _ in 0..25 {
                        super::note_after_limit(
                            &a,
                            &u,
                            if i % 2 == 0 { "DE · wg" } else { "TR · hy2" },
                            10,
                        );
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        let v = super::after_limit_of(&app, u.id);
        assert_eq!(
            (v["src"]["DE · wg"].as_i64(), v["src"]["TR · hy2"].as_i64()),
            (Some(1000), Some(1000))
        );
        // a huge count does not wrap around
        super::note_after_limit(&app, &u, "DE · wg", i64::MAX);
        assert_eq!(
            super::after_limit_of(&app, u.id)["src"]["DE · wg"].as_i64(),
            Some(i64::MAX)
        );
    }

    #[test]
    fn a_round_saves_its_counters_and_traffic_together_or_not_at_all() {
        use super::{save_round, PeerWrite};
        let app = crate::test_app();
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online,endpoint_mode,accept_all) VALUES('n1','DE','https://a','','t',1,'panel',1)", &[]).unwrap();
        let a = app
            .db
            .create_user("rnda", 10.0, 30, 1, "wg", "", "", 0)
            .unwrap();
        let b = app
            .db
            .create_user("rndb", 10.0, 30, 1, "wg", "", "", 0)
            .unwrap();
        app.db.exec("INSERT INTO peers(user_id,node_id,proto,privkey,pubkey,psk,ip) VALUES(?1,'n1','wg','k','PUBA','p','10.66.0.9')", &[&a.id]).unwrap();
        let peer = || app.db.peer(a.id, "n1", "wg").map(|p| (p.rx, p.tx));
        let used = |id: i64| app.db.user(id).map(|u| u.used_bytes);
        let writes = vec![PeerWrite {
            uid: a.id,
            node: "n1".into(),
            proto: "wg".into(),
            rx: 700,
            tx: 300,
        }];
        // the second user's write fails: the first one's counters must not move, or its bytes are lost for good
        app.db.exec(&format!("CREATE TRIGGER no_b BEFORE UPDATE ON users WHEN NEW.id={} BEGIN SELECT RAISE(ABORT,'refused'); END", b.id), &[]).unwrap();
        assert!(save_round(&app, &writes, &[(a.id, 1000, 1, 5), (b.id, 50, 1, 5)]).is_err());
        assert_eq!((peer(), used(a.id)), (Some((0, 0)), Some(0)));
        app.db.exec("DROP TRIGGER no_b", &[]).unwrap();
        save_round(&app, &writes, &[(a.id, 1000, 1, 5), (b.id, 50, 1, 5)]).unwrap();
        assert_eq!(
            (peer(), used(a.id), used(b.id)),
            (Some((700, 300)), Some(1000), Some(50))
        );
        // the total never wraps past the largest count
        app.db
            .exec(
                "UPDATE users SET used_bytes=?1 WHERE id=?2",
                &[&(i64::MAX - 5), &a.id],
            )
            .unwrap();
        save_round(&app, &[], &[(a.id, 100, 1, 5)]).unwrap();
        assert_eq!(used(a.id), Some(i64::MAX));
    }

    #[test]
    fn broken_counters_never_count_negative_or_wrap() {
        use super::peer_delta;
        assert_eq!(peer_delta(500, 500, 200, 300), 500);
        // the node's counters started again from 0
        assert_eq!(peer_delta(100, 0, 5000, 5000), 100);
        // a negative counter is nothing, not bytes taken back
        assert_eq!(peer_delta(-1_000_000, 10, 0, 0), 10);
        assert_eq!(peer_delta(i64::MAX, i64::MAX, 0, 0), i64::MAX);
        let mut m = std::collections::HashMap::new();
        super::add_to(&mut m, 1, i64::MAX);
        super::add_to(&mut m, 1, 5);
        super::add_to(&mut m, 2, -7);
        assert_eq!((m.get(&1), m.get(&2)), (Some(&i64::MAX), None));
    }

    #[test]
    fn a_server_is_read_by_one_task_at_a_time_even_when_one_panics() {
        use super::Reading;
        let r = Reading::start("rd-1").unwrap();
        assert!(Reading::start("rd-1").is_none());
        assert!(std::thread::spawn(move || {
            let _r = r;
            panic!("reading failed");
        })
        .join()
        .is_err());
        // the mark went with the task
        assert!(Reading::start("rd-1").is_some());
    }

    #[test]
    fn data_after_the_end_is_kept_by_source_and_goes_when_renewed() {
        let app = crate::test_app();
        let u = app
            .db
            .create_user("trial1", 0.5, 1, 1, "wg,xray", "", "", 0)
            .unwrap();
        super::note_after_limit(&app, &u, "Germany · wg", 1000);
        super::note_after_limit(&app, &u, "Germany · wg", 500);
        super::note_after_limit(&app, &u, "Turkey · xray", 0);
        let v = super::after_limit_of(&app, u.id);
        assert_eq!(v["src"]["Germany · wg"], 1500);
        assert!(v["src"]["Turkey · xray"].is_null());
        // xray / DNS counters name the server and protocol of their key
        app.db
            .exec(
                "UPDATE users SET used_bytes=?1 WHERE id=?2",
                &[&(1i64 << 30), &u.id],
            )
            .unwrap();
        crate::dns::panel::count_usage(
            &app,
            "xray_prev_de1",
            &serde_json::json!({ "run": "r", "users": { u.id.to_string(): [700] } }),
        );
        assert_eq!(super::after_limit_of(&app, u.id)["src"]["de1 · xray"], 700);
        // an active user's counters are not noted
        let ok = app
            .db
            .create_user("paid1", 50.0, 30, 1, "xray", "", "", 0)
            .unwrap();
        crate::dns::panel::count_usage(
            &app,
            "xray_prev_de1",
            &serde_json::json!({ "run": "r", "users": { ok.id.to_string(): [700] } }),
        );
        assert!(super::after_limit_of(&app, ok.id).is_null());
    }
}

#[cfg(test)]
mod hy2_code_tests {
    /// 3.85.2: a node gets every Hysteria2 user's derived password and only a digest of the account code; a login with
    /// the code of a link from before 3.51 still names its user, the digest itself or a wrong code names nobody
    #[test]
    fn a_node_never_gets_the_account_code() {
        let app = crate::test_app();
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online,endpoint_mode,accept_all) VALUES('n1','DE','https://a','','t',1,'panel',1)", &[]).unwrap();
        let u = app
            .db
            .create_user("ali", 0.0, 30, 1, "hy2", "", "", 0)
            .unwrap();
        let n = app.db.node("n1").unwrap();
        let (req, _) = super::desired_for(&app, &app.db.users(), &n);
        let wire = serde_json::to_string(&req).unwrap();
        assert!(!wire.contains(&u.code), "the account code went to the node");
        let pass = crate::creds::hy2_pass(&u);
        assert_eq!(
            crate::hy2::allowed_name(&req.hy2, &pass).as_deref(),
            Some("ali")
        );
        assert_eq!(
            crate::hy2::allowed_name(&req.hy2, &u.code).as_deref(),
            Some("ali")
        );
        let digest = crate::hy2::code_key(&u.code);
        assert!(req.hy2.contains_key(&digest));
        for wrong in [
            digest.as_str(),
            "",
            "123456789012345678901234567890123456789",
        ] {
            assert_eq!(crate::hy2::allowed_name(&req.hy2, wrong), None, "{}", wrong);
        }
    }
}

#[cfg(test)]
mod clean_info_tests {
    use serde_json::json;

    /// 3.85.2: what a node says about itself reaches the admin page without markup, control characters or depth
    #[test]
    fn a_node_cannot_put_markup_into_its_info() {
        let bad = json!({
            "version": "1<img src=x onerror=alert(1)>",
            "services": [{ "key": "panel\"><script>x()</script>", "state": "fa'iled`", "active": false }],
            "hy2_obfs": "abcDEF123+/=", "wg_port": 51820, "stats": { "cpu": 3.5 },
            "k<e>y": "v\u{0}\n",
            "deep": [[[[[[[[[["x"]]]]]]]]]],
        });
        let c = super::clean_info(bad, 0);
        let s = c.to_string();
        for x in ['<', '>', '`'] {
            assert!(!s.contains(x), "{} in {}", x, s);
        }
        assert_eq!(c["version"], json!("1img src=x onerror=alert(1)"));
        assert_eq!(c["services"][0]["key"], json!("panelscriptx()/script"));
        assert_eq!(c["services"][0]["state"], json!("failed"));
        // keys, ports and numbers that make configs are kept as they were
        assert_eq!(
            (
                c["hy2_obfs"].clone(),
                c["wg_port"].clone(),
                c["stats"]["cpu"].clone()
            ),
            (json!("abcDEF123+/="), json!(51820), json!(3.5))
        );
        assert_eq!(c["key"], json!("v"));
        assert!(s.len() < 400 && !s.contains("\"x\""), "{}", s);
        // what the panel reads from the database is cleaned too
        let n = crate::db::Node {
            info: json!({ "version": "<b>" }).to_string(),
            ..Default::default()
        };
        assert_eq!(crate::api::node_info(&n)["version"], json!("b"));
    }
}
