//! AmneziaWG tunnel between two servers (a layer-3 link, like WireGuard).
//!
//! The panel keeps one `AwgCfg` per tunnel (keys, obfuscation numbers, routing options) and hands
//! every side its own `AwgSpec`. The agent writes `/etc/amnezia/amneziawg/<iface>.conf` and brings
//! it up with `awg-quick` (kernel module or amneziawg-go). The obfuscation numbers are generated
//! once by the panel and sent to both sides, so they are always identical.
//!
//! Advanced: the AmneziaWG UDP can travel inside any Kanki transport (ws / wss / cdn / tcpmux /
//! quic / kcp). Then the engine carries the UDP and the interface only talks to 127.0.0.1.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const CONF_DIR: &str = "/etc/amnezia/amneziawg";
const PREFIX: &str = "kawg";

// ------------------------------------------------------------------ what the panel stores

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AwgCfg {
    /// subnet number: the link uses 10.88.N.0/30 (entry .1, exit .2)
    pub n: u8,
    /// UDP port of the interface (plain: on the listening side; wrapped: loopback only)
    pub port: u16,
    pub entry_priv: String,
    pub entry_pub: String,
    pub exit_priv: String,
    pub exit_pub: String,
    pub psk: String,
    /// "classic" | "heavy" | "mimic" (needs awg-tools 1.5 or newer: adds I1 decoy packets)
    pub profile: String,
    pub params: BTreeMap<String, String>,
    pub mtu: u16,
    pub keepalive: u16,
    /// carry the AmneziaWG UDP inside the chosen Kanki transport
    pub wrap: bool,
    /// wrapped: the local UDP port on the entry that the engine listens on
    pub wrap_port: u16,
    /// wrapped: drop AmneziaWG packets that do not come from the machine itself (no active probing)
    pub lockdown: bool,
    /// exit: masquerade what comes out of the link
    pub nat_exit: bool,
    /// entry: destination networks sent through the link ("1.1.1.1/32", "8.8.0.0/16")
    pub routes: Vec<String>,
    /// entry: all traffic coming FROM these networks (for example the VPN users 10.8.0.0/24) leaves through the link
    pub src_routes: Vec<String>,
    /// entry: public ports sent into the link ("443" or "8443:443")
    pub fwd_tcp: Vec<String>,
    pub fwd_udp: Vec<String>,
    /// where forwarded ports go (empty = the exit's address inside the link)
    pub fwd_target: String,
}

impl Default for AwgCfg {
    fn default() -> Self {
        AwgCfg {
            n: 0,
            port: 0,
            entry_priv: String::new(),
            entry_pub: String::new(),
            exit_priv: String::new(),
            exit_pub: String::new(),
            psk: String::new(),
            profile: "classic".into(),
            params: BTreeMap::new(),
            mtu: 0,
            keepalive: 25,
            wrap: false,
            wrap_port: 0,
            lockdown: true,
            nat_exit: true,
            routes: vec![],
            src_routes: vec![],
            fwd_tcp: vec![],
            fwd_udp: vec![],
            fwd_target: String::new(),
        }
    }
}

impl AwgCfg {
    pub fn entry_ip(&self) -> String {
        format!("10.88.{}.1", self.n)
    }
    pub fn exit_ip(&self) -> String {
        format!("10.88.{}.2", self.n)
    }
    pub fn mtu_or_default(&self) -> u16 {
        if self.mtu >= 1000 && self.mtu <= 1500 {
            self.mtu
        } else if self.wrap {
            1280
        } else {
            1380
        }
    }
}

// ------------------------------------------------------------------ what an agent gets

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct AwgSpec {
    /// id of the tunnel (the status is reported under it)
    pub tid: String,
    /// name of the interface, for example kawg1a2b3c4d
    pub iface: String,
    /// "entry" | "exit"
    pub role: String,
    pub private: String,
    pub peer_pub: String,
    pub psk: String,
    /// own address inside the link, "10.88.1.1/30"
    pub address: String,
    pub peer_ip: String,
    pub listen: u16,
    /// empty = wait for the other side
    pub endpoint: String,
    pub keepalive: u16,
    pub mtu: u16,
    pub params: BTreeMap<String, String>,
    pub lockdown: bool,
    pub nat_exit: bool,
    pub routes: Vec<String>,
    pub src_routes: Vec<String>,
    pub fwd_tcp: Vec<String>,
    pub fwd_udp: Vec<String>,
    pub fwd_target: String,
    /// UDP port to open in the firewall (0 = none)
    pub open_udp: u16,
    /// routing table used for the source rules
    pub table: u32,
}

pub fn iface_name(tid: &str) -> String {
    let s: String = tid
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect::<String>()
        .to_lowercase();
    format!("{}{}", PREFIX, s)
}

// ------------------------------------------------------------------ keys, base64, numbers

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64(data: &[u8]) -> String {
    let mut out = String::new();
    for ch in data.chunks(3) {
        let b = [ch[0], *ch.get(1).unwrap_or(&0), *ch.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64[((n >> 18) & 63) as usize] as char);
        out.push(B64[((n >> 12) & 63) as usize] as char);
        out.push(if ch.len() > 1 {
            B64[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if ch.len() > 2 {
            B64[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// (private, public), both base64, like `wg genkey` / `wg pubkey`
pub fn gen_keypair() -> (String, String) {
    use rand::RngCore;
    let mut k = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut k);
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;
    let p = x25519_dalek::x25519(k, x25519_dalek::X25519_BASEPOINT_BYTES);
    (b64(&k), b64(&p))
}

pub fn gen_psk() -> String {
    use rand::RngCore;
    let mut k = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut k);
    b64(&k)
}

fn rnd(lo: u32, hi: u32) -> u32 {
    use rand::Rng;
    rand::thread_rng().gen_range(lo..=hi)
}

fn hexs(b: &[u8]) -> String {
    b.iter().map(|x| format!("{:02x}", x)).collect()
}

/// Obfuscation numbers. Both ends must have exactly the same values.
/// classic = AmneziaWG 1.0 numbers; heavy = more junk packets and bigger paddings;
/// mimic = classic + I1 (a decoy packet that looks like a QUIC Initial before every handshake).
pub fn gen_params(profile: &str) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    let (jc, jmin, jspan) = match profile {
        "heavy" => (rnd(8, 12), rnd(60, 120), rnd(500, 900)),
        _ => (rnd(4, 8), rnd(40, 80), rnd(300, 700)),
    };
    let jmax = (jmin + jspan).min(1200);
    let (s1, mut s2) = match profile {
        "heavy" => (rnd(40, 150), rnd(40, 150)),
        _ => (rnd(15, 100), rnd(15, 100)),
    };
    // the two paddings must differ and S1 + 56 must not equal S2 (the packets would look alike)
    while s2 == s1 || s1 + 56 == s2 {
        s2 = rnd(15, 150);
    }
    // header types: four different numbers above 4 (1..4 are the plain WireGuard types)
    let mut h: Vec<u32> = vec![];
    while h.len() < 4 {
        let v = rnd(5, 2_000_000_000);
        if !h.contains(&v) {
            h.push(v);
        }
    }
    m.insert("Jc".into(), jc.to_string());
    m.insert("Jmin".into(), jmin.to_string());
    m.insert("Jmax".into(), jmax.to_string());
    m.insert("S1".into(), s1.to_string());
    m.insert("S2".into(), s2.to_string());
    for (i, v) in h.iter().enumerate() {
        m.insert(format!("H{}", i + 1), v.to_string());
    }
    if profile == "mimic" {
        use rand::RngCore;
        // QUIC long header (version 1) + random connection ids + a timestamp
        let mut cid = [0u8; 8];
        rand::rngs::OsRng.fill_bytes(&mut cid);
        m.insert(
            "I1".into(),
            format!("<b 0xc00000000108{}00><r {}><t>", hexs(&cid), rnd(180, 400)),
        );
    }
    m
}

// ------------------------------------------------------------------ config text

pub(crate) fn cidr_ok(s: &str) -> bool {
    let (a, b) = match s.split_once('/') {
        Some((a, b)) => (a, b.parse::<u8>().ok()),
        None => (s, Some(32)),
    };
    a.parse::<std::net::Ipv4Addr>().is_ok() && b.map(|x| x <= 32).unwrap_or(false)
}

/// "1.2.3.4" -> "1.2.3.4/32"; anything that is not an IPv4 network is dropped
pub fn clean_cidrs(list: &[String]) -> Vec<String> {
    let mut out = vec![];
    for it in list {
        for p in it.split(|c: char| c == ',' || c.is_whitespace()) {
            let p = p.trim();
            if p.is_empty() || !cidr_ok(p) {
                continue;
            }
            let v = if p.contains('/') {
                p.to_string()
            } else {
                format!("{}/32", p)
            };
            if !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

fn fwd_pairs(list: &[String]) -> Vec<(u16, u16)> {
    super::engine::parse_ports(list)
}

/// "10.88.3.1" -> "10.88.3.0/30"
fn net30(ip: &str) -> String {
    match ip.rsplit_once('.') {
        Some((a, _)) => format!("{}.0/30", a),
        None => format!("{}/30", ip),
    }
}

fn target_of(s: &AwgSpec) -> String {
    let t = s.fwd_target.trim();
    if t.is_empty() {
        s.peer_ip.clone()
    } else {
        t.to_string()
    }
}

/// The values of a spec as they may go into the file: no line breaks anywhere (a line break in any value
/// would start a new line of the file, for example a PostUp of its own that runs as root), and the
/// addresses that go into the PostUp commands only when they are addresses (the panel cleans them too:
/// this is the agent's own check).
fn safe(s: &AwgSpec) -> AwgSpec {
    let one = |v: &str| {
        v.chars()
            .filter(|c| *c != '\n' && *c != '\r')
            .collect::<String>()
    };
    let mut x = s.clone();
    for f in [
        &mut x.tid,
        &mut x.iface,
        &mut x.role,
        &mut x.private,
        &mut x.peer_pub,
        &mut x.psk,
        &mut x.address,
        &mut x.peer_ip,
        &mut x.endpoint,
        &mut x.fwd_target,
    ] {
        *f = one(f);
    }
    // only the AmneziaWG options (a key such as PostUp would run a command as root)
    const KEYS: &[&str] = &[
        "Jc", "Jmin", "Jmax", "S1", "S2", "S3", "S4", "H1", "H2", "H3", "H4", "I1", "I2", "I3",
        "I4", "I5",
    ];
    x.params = s
        .params
        .iter()
        .filter(|(k, _)| KEYS.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), one(v)))
        .collect();
    x.routes.retain(|r| cidr_ok(r.trim()));
    x.src_routes.retain(|r| cidr_ok(r.trim()));
    if !x.peer_ip.is_empty() && x.peer_ip.parse::<std::net::IpAddr>().is_err() {
        x.peer_ip.clear();
    }
    if !x.fwd_target.trim().is_empty() && x.fwd_target.trim().parse::<std::net::IpAddr>().is_err() {
        x.fwd_target.clear();
    }
    if !x.address.is_empty() && !cidr_ok(&x.address) {
        x.address.clear();
    }
    x
}

/// Networks the far end of a tunnel never reaches through an exit unless the admin named them: this machine,
/// private and carrier networks, link-local (the cloud metadata service) and multicast
const PRIVATE_V4: &[&str] = &[
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "224.0.0.0/4",
];

/// 3.85: what an exit lets in from its tunnel interface, as `INPUT ...` / `FORWARD ...` rules in the order they are
/// inserted (each `-I` goes on top, so the last one here is the first one checked). The entry (or anyone holding
/// its key) reached SSH, the panel, the agent and the cloud metadata service of the exit through it. Now:
/// INPUT only replies, ping and the forwarded ports when they end here; FORWARD nothing private but the forward
/// target and the routes the admin sent through the tunnel; the metadata address never.
fn exit_isolation(s: &AwgSpec) -> Vec<String> {
    let mut v = vec!["INPUT -i %i -j DROP".to_string()];
    if s.fwd_target.trim().is_empty() {
        for (proto, list) in [("tcp", &s.fwd_tcp), ("udp", &s.fwd_udp)] {
            let mut ports: Vec<u16> = fwd_pairs(list).into_iter().map(|p| p.1).collect();
            ports.sort_unstable();
            ports.dedup();
            for p in ports {
                v.push(format!("INPUT -i %i -p {} --dport {} -j ACCEPT", proto, p));
            }
        }
    }
    v.push("INPUT -i %i -p icmp --icmp-type echo-request -j ACCEPT".into());
    v.push("INPUT -i %i -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT".into());
    for net in PRIVATE_V4 {
        v.push(format!("FORWARD -i %i -d {} -j DROP", net));
    }
    let mut allow: Vec<String> = s
        .routes
        .iter()
        .map(|r| r.trim().to_string())
        .filter(|r| cidr_ok(r))
        .collect();
    if let Ok(ip) = s.fwd_target.trim().parse::<std::net::Ipv4Addr>() {
        allow.push(format!("{}/32", ip));
    }
    allow.dedup();
    for a in allow {
        v.push(format!("FORWARD -i %i -d {} -j ACCEPT", a));
    }
    v.push("FORWARD -i %i -d 169.254.169.254/32 -j DROP".into());
    v
}

/// the text of the .conf file (also what the panel offers for download)
pub fn render(s: &AwgSpec) -> String {
    let s = &safe(s);
    let mut c = String::new();
    c.push_str("# written by kanki-panel: changes are overwritten\n[Interface]\n");
    c.push_str(&format!(
        "PrivateKey = {}\nAddress = {}\nListenPort = {}\nMTU = {}\nTable = off\n",
        s.private, s.address, s.listen, s.mtu
    ));
    for (k, v) in &s.params {
        c.push_str(&format!("{} = {}\n", k, v));
    }
    let mut up: Vec<String> = vec![];
    let mut down: Vec<String> = vec![];
    let mut both = |add: String, del: String| {
        up.push(add);
        down.push(del);
    };
    // -w: wait for the xtables lock (another rule change at the same moment failed the whole PostUp line)
    let ipt = |a: &str| format!("iptables -w {} || true", a);
    // let the traffic through the interface
    both(
        ipt("-I FORWARD -i %i -j ACCEPT"),
        ipt("-D FORWARD -i %i -j ACCEPT"),
    );
    both(
        ipt("-I FORWARD -o %i -j ACCEPT"),
        ipt("-D FORWARD -o %i -j ACCEPT"),
    );
    if s.lockdown {
        // wrapped: the interface is only for the machine itself; nobody can probe the port
        let r = format!("-p udp --dport {} ! -i lo -j DROP", s.listen);
        both(
            ipt(&format!("-I INPUT {}", r)),
            ipt(&format!("-D INPUT {}", r)),
        );
    }
    if s.role == "exit" {
        if s.nat_exit {
            let r = format!(
                "-t nat -A POSTROUTING -s {} ! -o %i -j MASQUERADE",
                net30(&s.peer_ip)
            );
            both(ipt(&r), ipt(&r.replace("-A POSTROUTING", "-D POSTROUTING")));
        }
        for r in exit_isolation(s) {
            both(ipt(&format!("-I {}", r)), ipt(&format!("-D {}", r)));
        }
    } else {
        let any = !s.routes.is_empty()
            || !s.src_routes.is_empty()
            || !s.fwd_tcp.is_empty()
            || !s.fwd_udp.is_empty();
        if any {
            // the exit only knows the address of this end; everything else is hidden behind it
            let r = "-t nat -A POSTROUTING -o %i -j MASQUERADE".to_string();
            both(ipt(&r), ipt(&r.replace("-A POSTROUTING", "-D POSTROUTING")));
        }
        for r in &s.routes {
            both(
                format!("ip route replace {} dev %i || true", r),
                format!("ip route del {} dev %i || true", r),
            );
        }
        if !s.src_routes.is_empty() {
            both(
                format!("ip route replace default dev %i table {} || true", s.table),
                format!("ip route flush table {} || true", s.table),
            );
            for r in &s.src_routes {
                both(
                    format!(
                        "ip rule add from {} table {} priority 1{} || true",
                        r,
                        s.table,
                        s.table % 1000
                    ),
                    format!(
                        "ip rule del from {} table {} priority 1{} || true",
                        r,
                        s.table,
                        s.table % 1000
                    ),
                );
            }
        }
        let tgt = target_of(s);
        if (!s.fwd_tcp.is_empty() || !s.fwd_udp.is_empty()) && tgt != s.peer_ip {
            both(
                format!("ip route replace {}/32 dev %i || true", tgt),
                format!("ip route del {}/32 dev %i || true", tgt),
            );
        }
        for (proto, list) in [("tcp", &s.fwd_tcp), ("udp", &s.fwd_udp)] {
            for (a, b) in fwd_pairs(list) {
                // 3.85: only what comes to this machine (a packet routed through it to another host on that port
                // was taken into the tunnel too)
                let r = format!("-t nat -A PREROUTING -p {} -m addrtype --dst-type LOCAL --dport {} -j DNAT --to-destination {}:{}", proto, a, tgt, b);
                both(ipt(&r), ipt(&r.replace("-A PREROUTING", "-D PREROUTING")));
            }
        }
    }
    c.push_str("PostUp = sysctl -w net.ipv4.ip_forward=1 >/dev/null || true\n");
    for l in &up {
        c.push_str(&format!("PostUp = {}\n", l));
    }
    for l in down.iter().rev() {
        c.push_str(&format!("PostDown = {}\n", l));
    }
    c.push_str(&format!(
        "\n[Peer]\nPublicKey = {}\nPresharedKey = {}\n",
        s.peer_pub, s.psk
    ));
    let mut allowed = vec![format!("{}/32", s.peer_ip)];
    if s.role == "entry" {
        allowed.extend(s.routes.iter().cloned());
        if !s.src_routes.is_empty() {
            allowed.push("0.0.0.0/0".into());
        }
        let tgt = target_of(s);
        if tgt != s.peer_ip
            && !s
                .fwd_tcp
                .iter()
                .chain(s.fwd_udp.iter())
                .all(|x| x.trim().is_empty())
        {
            allowed.push(format!("{}/32", tgt));
        }
    } else {
        // the exit accepts whatever the entry sends (it is all behind the entry's one address)
        allowed = vec![format!("{}/32", s.peer_ip)];
    }
    allowed.dedup();
    c.push_str(&format!("AllowedIPs = {}\n", allowed.join(", ")));
    if !s.endpoint.is_empty() {
        c.push_str(&format!("Endpoint = {}\n", s.endpoint));
    }
    if s.keepalive > 0 {
        c.push_str(&format!("PersistentKeepalive = {}\n", s.keepalive));
    }
    c
}

// ------------------------------------------------------------------ running it

#[derive(Default)]
struct Shared {
    want: Vec<AwgSpec>,
    stamp: Option<Instant>,
    errors: HashMap<String, String>,
    rtt: HashMap<String, u64>,
    /// the last try to install the tools and when (a failure is tried again after `INSTALL_RETRY`)
    installed: Option<(Result<(), String>, Instant)>,
    since: HashMap<String, u64>,
}

fn shared() -> &'static Mutex<Shared> {
    static S: OnceLock<Mutex<Shared>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Shared::default()))
}

fn busy() -> &'static AtomicBool {
    static B: AtomicBool = AtomicBool::new(false);
    &B
}

/// Locks the shared state, recovering the data even if a previous panic poisoned the lock. A
/// wedged lock must never stop reconcile from running again: if it did, a removed AmneziaWG
/// interface would never be brought down and would keep its UDP port (a kernel interface holds the
/// port across restarts), which is exactly the "the port stays busy after I delete the tunnel" bug.
fn guard() -> std::sync::MutexGuard<'static, Shared> {
    shared().lock().unwrap_or_else(|e| e.into_inner())
}

/// Clears the `busy` flag whatever happens to the worker thread (even a panic inside reconcile),
/// so the next `set_desired` can always start a fresh reconcile instead of being locked out forever.
struct BusyGuard;
impl Drop for BusyGuard {
    fn drop(&mut self) {
        busy().store(false, Ordering::SeqCst);
    }
}

use super::sys::{have, logged, run, run_env};

/// 3.85: a failed install is tried again after this long (it ran apt on every reconcile, every few seconds)
const INSTALL_RETRY: Duration = Duration::from_secs(600);

/// installs AmneziaWG (and iptables) on Debian / Ubuntu the first time it is needed
fn ensure_tools() -> Result<(), String> {
    if have("awg-quick") && have("awg") && have("iptables") && have("ip") {
        return Ok(());
    }
    if !have("apt-get") {
        return Err("awg-quick is not installed (only Debian / Ubuntu are installed automatically). Install amneziawg-tools and amneziawg-go / the kernel module".into());
    }
    eprintln!("awg tunnel: installing AmneziaWG ...");
    let env = [("DEBIAN_FRONTEND", "noninteractive")];
    let apt = |args: &[&str]| {
        let (ok, out) = run_env("apt-get", args, &env, 600);
        if !ok {
            eprintln!(
                "awg tunnel: apt-get {} failed: {}",
                args.join(" "),
                super::sys::last_line(&out)
            );
        }
        ok
    };
    if !have("add-apt-repository") {
        apt(&["install", "-y", "-qq", "software-properties-common"]);
    }
    if !run_env("add-apt-repository", &["-y", "ppa:amnezia/ppa"], &env, 300).0 {
        eprintln!("awg tunnel: the Amnezia PPA could not be added");
    }
    apt(&["update", "-qq"]);
    apt(&["install", "-y", "-qq", "iproute2", "iptables"]);
    // the kernel module package first, then the DKMS build, then the tools alone (amneziawg-go does the rest)
    for pkgs in [
        ["amneziawg", "amneziawg-tools"].as_slice(),
        &["amneziawg-dkms", "amneziawg-tools"],
        &["amneziawg-tools"],
    ] {
        if apt(&[&["install", "-y", "-qq"][..], pkgs].concat()) {
            break;
        }
    }
    if have("awg-quick") && have("awg") {
        Ok(())
    } else {
        Err("could not install AmneziaWG automatically: run apt install amneziawg amneziawg-tools on this server".into())
    }
}

fn up_now(iface: &str) -> bool {
    run("awg", &["show", iface], 10).0
}

fn down(iface: &str) {
    logged(
        &format!("awg tunnel {}", iface),
        "awg-quick",
        &["down", iface],
        60,
    );
}

fn conf_path(iface: &str) -> String {
    format!("{}/{}.conf", CONF_DIR, iface)
}

fn reconcile() {
    let want = guard().want.clone();
    let tools = if want.is_empty() {
        // no AmneziaWG interface is wanted: do not touch the system (before, every tunnel server
        // added the Amnezia PPA and installed its packages at start even if it never ran an AmneziaWG link)
        Ok(())
    } else {
        let cached = guard().installed.clone();
        match cached {
            Some((Ok(()), _)) => Ok(()),
            Some((Err(e), at)) if at.elapsed() < INSTALL_RETRY => Err(e),
            _ => {
                let r = ensure_tools();
                guard().installed = Some((r.clone(), Instant::now()));
                r
            }
        }
    };
    // interfaces that are not wanted any more
    if let Ok(rd) = std::fs::read_dir(CONF_DIR) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if let Some(i) = name.strip_suffix(".conf") {
                if i.starts_with(PREFIX) && !want.iter().any(|w| w.iface == i) {
                    eprintln!("awg tunnel {}: removing", i);
                    // only interfaces this agent made: the name went into a command line
                    if i.len() <= 15 && i.chars().all(|c| c.is_ascii_alphanumeric()) {
                        down(i);
                    }
                    super::sys::remove(&e.path());
                }
            }
        }
    }
    for w in &want {
        let mut err = String::new();
        match &tools {
            Err(e) => err = e.clone(),
            Ok(()) => {
                let text = render(w);
                let path = conf_path(&w.iface);
                let same = std::fs::read_to_string(&path)
                    .map(|t| t == text)
                    .unwrap_or(false);
                let up = up_now(&w.iface);
                if !same || !up {
                    if up {
                        down(&w.iface);
                    }
                    // 3.85: the private key goes in at once with 0600, in one rename (it was written world-readable
                    // and chmod-ed after)
                    if let Err(e) = std::fs::create_dir_all(CONF_DIR)
                        .and_then(|_| crate::util::write_private(&path, &text))
                    {
                        err = format!("cannot write {}: {}", path, e);
                    } else {
                        let (ok, out) = run("awg-quick", &["up", &w.iface], 120);
                        if !ok {
                            err = format!("awg-quick up: {}", super::sys::last_line(&out));
                            down(&w.iface);
                        } else {
                            eprintln!("awg tunnel {}: up", w.iface);
                            guard()
                                .since
                                .insert(w.iface.clone(), crate::util::now() as u64);
                        }
                    }
                }
                if err.is_empty() {
                    // delay to the other end of the link (only meaningful once it answers)
                    let (ok, out) = run(
                        "ping",
                        &["-n", "-c", "1", "-W", "1", "-I", &w.iface, "--", &w.peer_ip],
                        5,
                    );
                    if let Some(v) = ok.then(|| super::sys::ping_ms(&out)).flatten() {
                        guard().rtt.insert(w.iface.clone(), v);
                    }
                }
            }
        }
        guard().errors.insert(w.iface.clone(), err);
    }
}

/// Called every few seconds with the interfaces this server should have. Work runs on a background
/// thread (the first run may install packages), so the agent keeps reporting meanwhile.
pub fn set_desired(want: Vec<AwgSpec>) {
    // the interface name and the peer address go into shell commands: only names this panel makes
    let want: Vec<AwgSpec> = want
        .into_iter()
        .filter(|w| {
            w.iface.starts_with(PREFIX)
                && w.iface.len() <= 15
                && w.iface.chars().all(|c| c.is_ascii_alphanumeric())
        })
        .map(|mut w| {
            if !w.peer_ip.is_empty() && w.peer_ip.parse::<std::net::IpAddr>().is_err() {
                w.peer_ip.clear();
            }
            w
        })
        .collect();
    // (3.63) ping, loss and jitter once a minute from the entry, through the link's inner address
    super::meter::set_targets(
        "awg",
        want.iter()
            .filter(|w| w.role == "entry" && !w.peer_ip.is_empty())
            .map(|w| (w.tid.clone(), super::meter::Target::Ping(w.peer_ip.clone())))
            .collect(),
    );
    let run = {
        let mut s = guard();
        let changed = s.want != want;
        let stale = s
            .stamp
            .map(|t| t.elapsed() > Duration::from_secs(20))
            .unwrap_or(true);
        if changed {
            s.want = want;
        }
        changed || stale
    };
    if !run {
        return;
    }
    if busy().swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        // the flag is cleared on the way out no matter what (see BusyGuard)
        let _reset = BusyGuard;
        loop {
            let before = guard().want.clone();
            // a panic inside reconcile (a failed command, a bad config) must not kill the worker and
            // leave `busy` stuck: catch it, record the time, and carry on with the next round
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(reconcile));
            guard().stamp = Some(Instant::now());
            if r.is_err() {
                // a reconcile that panicked will keep panicking on the same input: stop looping and
                // wait for the next set_desired rather than spin
                break;
            }
            if guard().want == before {
                break;
            }
        }
    });
}

/// status of every wanted interface, shaped like the engine's status so the panel treats it alike
pub fn statuses() -> Vec<super::engine::Status> {
    let (want, errors, rtt, since) = {
        let s = guard();
        (
            s.want.clone(),
            s.errors.clone(),
            s.rtt.clone(),
            s.since.clone(),
        )
    };
    let now = crate::util::now();
    let mut out = vec![];
    for w in want {
        let (_, dump) = run("awg", &["show", &w.iface, "dump"], 10);
        let mut hs = 0i64;
        let (mut rx, mut tx) = (0u64, 0u64);
        for line in dump.lines().skip(1) {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() >= 7 {
                hs = f[4].parse().unwrap_or(0);
                rx = f[5].parse().unwrap_or(0);
                tx = f[6].parse().unwrap_or(0);
            }
        }
        let alive = hs > 0 && now - hs < 180;
        let mut e = errors.get(&w.iface).cloned().unwrap_or_default();
        if e.is_empty() && !alive && !dump.is_empty() {
            e = "interface is up, waiting for the other side (handshake)".into();
        }
        out.push(super::engine::Status {
            id: w.tid.clone(),
            role: w.role.clone(),
            links: if alive { 1 } else { 0 },
            want: 1,
            rtt_ms: if alive {
                rtt.get(&w.iface).cloned().unwrap_or(0)
            } else {
                0
            },
            rx_bytes: rx,
            tx_bytes: tx,
            streams: 0,
            udp_flows: 0,
            error: e,
            since: if alive {
                since.get(&w.iface).cloned().unwrap_or(0)
            } else {
                0
            },
            transport: "awg".into(),
            listening: w.endpoint.is_empty(),
            probe: None,
            quality: if alive && w.role == "entry" {
                super::meter::get(&w.tid)
            } else {
                None
            },
            lanes: 0,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values that end up in the root PostUp commands cannot carry a second command
    #[test]
    fn only_real_networks_reach_the_shell() {
        let mut params = BTreeMap::new();
        params.insert("Jc".to_string(), "4".to_string());
        params.insert("PostUp = rm".to_string(), "x".to_string());
        let s = AwgSpec {
            iface: "kawg1".into(),
            role: "entry".into(),
            address: "10.88.1.1/30\nPostUp = touch /tmp/x".into(),
            peer_ip: "10.88.1.2; reboot".into(),
            src_routes: vec!["10.0.0.0/8".into(), "1.2.3.4/32; rm -rf /".into()],
            params,
            ..Default::default()
        };
        let c = render(&s);
        assert!(c.contains("Jc = 4"));
        assert!(c.contains("10.0.0.0/8"));
        assert!(
            !c.contains("rm -rf")
                && !c.contains("reboot")
                && !c.contains("touch")
                && !c.contains("PostUp = rm")
        );
    }

    /// The entry reaches only the forwarded ports and the routes it was given on the exit: never SSH, the panel or
    /// the cloud metadata service
    #[test]
    fn an_exit_lets_the_tunnel_reach_only_what_was_forwarded() {
        let s = AwgSpec {
            iface: "kawg1".into(),
            role: "exit".into(),
            address: "10.88.1.2/30".into(),
            peer_ip: "10.88.1.1".into(),
            fwd_tcp: vec!["8443:443".into()],
            fwd_udp: vec!["51820".into()],
            routes: vec!["192.168.50.0/24".into()],
            ..Default::default()
        };
        let c = render(&s);
        let up: Vec<&str> = c
            .lines()
            .filter(|l| l.starts_with("PostUp = iptables"))
            .collect();
        let pos = |needle: &str| {
            up.iter()
                .position(|l| l.contains(needle))
                .unwrap_or_else(|| panic!("{needle} missing: {up:#?}"))
        };
        // inserted at the top one after another: the DROP goes in first, so it is checked last
        assert!(pos("-I INPUT -i %i -j DROP") < pos("-I INPUT -i %i -p tcp --dport 443 -j ACCEPT"));
        assert!(pos("-p udp --dport 51820 -j ACCEPT") > pos("-I INPUT -i %i -j DROP"));
        assert!(!up
            .iter()
            .any(|l| l.contains("--dport 22 ") || l.contains("--dport 8443 -j ACCEPT")));
        assert!(
            pos("-I FORWARD -i %i -d 192.168.0.0/16 -j DROP")
                < pos("-I FORWARD -i %i -d 192.168.50.0/24 -j ACCEPT")
        );
        assert!(pos("-d 192.168.50.0/24 -j ACCEPT") < pos("-d 169.254.169.254/32 -j DROP"));
        assert!(c.contains("PostDown = iptables -w -D INPUT -i %i -j DROP || true"));
        // a forward to another host: nothing of the exit itself is opened, the host is let through
        let t = AwgSpec {
            fwd_target: "10.1.2.3".into(),
            ..s.clone()
        };
        let c = render(&t);
        assert!(
            !c.contains("--dport 443 -j ACCEPT")
                && c.contains("-I FORWARD -i %i -d 10.1.2.3/32 -j ACCEPT")
        );
        // the entry DNATs only what is addressed to it
        let e = AwgSpec {
            role: "entry".into(),
            ..s
        };
        assert!(render(&e).contains("-t nat -A PREROUTING -p tcp -m addrtype --dst-type LOCAL --dport 8443 -j DNAT --to-destination 10.88.1.1:443"));
    }

    /// The core of the port-leak fix: a panic that poisons the shared lock must not wedge the
    /// AmneziaWG worker. `guard()` has to keep handing back the data so reconcile can run again and
    /// bring down removed interfaces (otherwise their UDP ports stay held forever).
    #[test]
    fn a_poisoned_lock_does_not_wedge_the_worker() {
        // poison the lock on purpose, the way a real panic inside a held guard would
        let _ = std::panic::catch_unwind(|| {
            let _g = shared().lock().unwrap_or_else(|e| e.into_inner());
            panic!("boom while holding the lock");
        });
        assert!(
            shared().lock().is_err(),
            "the lock must now be poisoned for the test to mean anything"
        );

        // guard() must still work (recover the data), not panic
        let before = guard().want.len();
        guard().stamp = Some(Instant::now());
        assert_eq!(
            guard().want.len(),
            before,
            "guard() recovered the data after poisoning"
        );
    }

    /// The busy flag must be released even if the worker thread unwinds, so the next set_desired is
    /// never locked out.
    #[test]
    fn busy_guard_always_clears_the_flag() {
        busy().store(false, Ordering::SeqCst);
        let _ = std::panic::catch_unwind(|| {
            let _reset = BusyGuard;
            busy().store(true, Ordering::SeqCst);
            panic!("worker blew up");
        });
        assert!(
            !busy().load(Ordering::SeqCst),
            "busy must be false again after a panic in the worker"
        );
    }
}
