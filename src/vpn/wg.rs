//! کنترل WireGuard و AmneziaWG با ابزارهای wg/awg
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};

pub const WG_IF: &str = "wg0";
pub const AWG_IF: &str = "awg0";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PeerSpec {
    pub pubkey: String,
    pub psk: String,
    pub ip: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PeerStat {
    pub rx: i64,
    pub tx: i64,
    pub handshake: i64,
    /// the addresses this key was used from in the last minute, oldest first (an older node sends none)
    #[serde(default)]
    pub eps: Vec<Ep>,
    /// how many times the key's address changed in the last minute: one device that changes network
    /// changes it once, two devices with the same config keep taking it from each other
    #[serde(default)]
    pub flips: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Ep {
    pub at: String,
    pub first: i64,
    pub last: i64,
}

#[derive(Default)]
struct Track {
    eps: Vec<Ep>,
    cur: String,
    flips: std::collections::VecDeque<i64>,
}

fn tracks() -> &'static std::sync::Mutex<HashMap<(String, String), Track>> {
    static T: std::sync::OnceLock<std::sync::Mutex<HashMap<(String, String), Track>>> =
        std::sync::OnceLock::new();
    T.get_or_init(Default::default)
}

/// Every 2 seconds: from which address each key sends (`wg show <if> endpoints`)
fn start_sampler() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::thread::spawn(|| loop {
            for proto in ["wg", "awg"] {
                if !available(proto) {
                    continue;
                }
                let (t, i) = tool(proto);
                let out = run(t, &["show", i, "endpoints"], None).unwrap_or_default();
                note_endpoints(proto, &out, crate::util::now());
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        });
    });
}

fn note_endpoints(proto: &str, out: &str, now: i64) {
    let mut tr = tracks().lock().unwrap_or_else(|e| e.into_inner());
    for line in out.lines() {
        let Some((k, at)) = line.split_once('\t') else {
            continue;
        };
        if at.trim().is_empty() || at.contains("(none)") {
            continue;
        }
        let t = tr.entry((proto.to_string(), k.to_string())).or_default();
        let at = at.trim().to_string();
        if t.cur != at {
            if !t.cur.is_empty() {
                t.flips.push_back(now);
            }
            t.cur = at.clone();
        }
        match t.eps.iter_mut().find(|e| e.at == at) {
            Some(e) => e.last = now,
            None => t.eps.push(Ep {
                at,
                first: now,
                last: now,
            }),
        }
        t.eps.retain(|e| now - e.last < 60);
        while t.flips.front().is_some_and(|f| now - f >= 60) {
            t.flips.pop_front();
        }
    }
    tr.retain(|_, t| t.eps.iter().any(|e| now - e.last < 60));
}

/// The interface's listen port, read at most once a minute (the block list asked the tool once per address)
pub(crate) fn port_of(proto: &str) -> Option<u16> {
    static C: std::sync::OnceLock<
        std::sync::Mutex<HashMap<String, (std::time::Instant, Option<u16>)>>,
    > = std::sync::OnceLock::new();
    let mut c = C
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some((at, p)) = c.get(proto) {
        if at.elapsed() < std::time::Duration::from_secs(60) {
            return *p;
        }
    }
    let p = listen_port(proto).trim().parse().ok();
    c.insert(proto.to_string(), (std::time::Instant::now(), p));
    p
}

fn run(cmd: &str, args: &[&str], stdin: Option<&str>) -> Option<String> {
    let mut c = Command::new(cmd);
    c.args(args).stdout(Stdio::piped()).stderr(Stdio::null());
    if stdin.is_some() {
        c.stdin(Stdio::piped());
    }
    let mut ch = c.spawn().ok()?;
    if let Some(s) = stdin {
        // the pipe is closed when `i` goes, so the tool sees the end of its input
        if let Some(mut i) = ch.stdin.take() {
            if i.write_all(s.as_bytes()).is_err() {
                let _ = ch.kill();
                let _ = ch.wait();
                return None;
            }
        }
    }
    let out = ch.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// A WireGuard key pair (private, public) as `wg genkey` / `wg pubkey` make it. Made here: the panel's own server runs
/// no core and has no `wg` tool
pub fn genkey() -> (String, String) {
    let mut k: [u8; 32] = rand::random();
    k[0] &= 248;
    k[31] = (k[31] & 127) | 64;
    let p = x25519_dalek::x25519(k, x25519_dalek::X25519_BASEPOINT_BYTES);
    (crate::util::b64(&k), crate::util::b64(&p))
}

/// A preshared key as `wg genpsk` makes it
pub fn genpsk() -> String {
    let k: [u8; 32] = rand::random();
    crate::util::b64(&k)
}

fn tool(proto: &str) -> (&'static str, &'static str) {
    if proto == "awg" {
        ("awg", AWG_IF)
    } else {
        ("wg", WG_IF)
    }
}

/// اینترفیس روشن است؟
pub fn available(proto: &str) -> bool {
    let (t, i) = tool(proto);
    run(t, &["show", i, "public-key"], None).is_some()
}

pub fn iface_pub(proto: &str) -> String {
    let (t, i) = tool(proto);
    run(t, &["show", i, "public-key"], None).unwrap_or_default()
}

pub fn listen_port(proto: &str) -> String {
    let (t, i) = tool(proto);
    run(t, &["show", i, "listen-port"], None).unwrap_or_default()
}

/// آمار پیرها: کلید عمومی ← (rx, tx, آخرین هندشیک)
pub fn dump(proto: &str) -> HashMap<String, PeerStat> {
    start_sampler();
    let (t, i) = tool(proto);
    let mut m = HashMap::new();
    if let Some(out) = run(t, &["show", i, "dump"], None) {
        for line in out.lines().skip(1) {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() >= 7 {
                let (eps, flips) = tracks()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&(proto.to_string(), f[0].to_string()))
                    .map(|t| {
                        let mut e = t.eps.clone();
                        e.sort_by_key(|x| x.first);
                        (e, t.flips.len() as u32)
                    })
                    .unwrap_or_default();
                m.insert(
                    f[0].to_string(),
                    PeerStat {
                        handshake: f[4].parse().unwrap_or(0),
                        rx: f[5].parse().unwrap_or(0),
                        tx: f[6].parse().unwrap_or(0),
                        eps,
                        flips,
                    },
                );
            }
        }
    }
    m
}

/// پیرهای اینترفیس را دقیقاً برابر لیست خواسته‌شده می‌کند و آمار را برمی‌گرداند
/// (a key taken off is in it too, with its last counters and no handshake, so its last traffic counts)
pub fn apply(proto: &str, desired: &[PeerSpec]) -> HashMap<String, PeerStat> {
    if !available(proto) {
        return HashMap::new();
    }
    let (t, i) = tool(proto);
    let current = dump(proto);
    let want: HashMap<&str, &PeerSpec> = desired.iter().map(|p| (p.pubkey.as_str(), p)).collect();
    let mut removed: HashMap<String, PeerStat> = HashMap::new();
    let gone: Vec<&str> = current
        .keys()
        .filter(|k| !want.contains_key(k.as_str()))
        .map(|k| k.as_str())
        .collect();
    for k in &gone {
        if let Some(st) = current.get(*k) {
            removed.insert(
                k.to_string(),
                PeerStat {
                    rx: st.rx,
                    tx: st.tx,
                    handshake: 0,
                    eps: vec![],
                    flips: 0,
                },
            );
        }
    }
    // 3.85: many keys per call (one process per key took minutes on a server with thousands of users)
    for chunk in gone.chunks(BATCH) {
        if run(t, &remove_args(i, chunk), None).is_none() {
            // a key still there stays in the stats below and is taken off on the next round
            eprintln!("{}: {} peer(s) could not be taken off", proto, chunk.len());
        }
    }
    let new: Vec<&PeerSpec> = desired
        .iter()
        .filter(|p| !current.contains_key(&p.pubkey))
        .filter(|p| peer_ok(p, proto))
        .collect();
    for chunk in new.chunks(BATCH) {
        // the preshared keys go on stdin, never through a file on disk
        if run(t, &["addconf", i, "/dev/stdin"], Some(&peers_conf(chunk))).is_none() {
            // one bad peer must not keep the others out: each on its own
            for p in chunk {
                if run(t, &["addconf", i, "/dev/stdin"], Some(&peers_conf(&[p]))).is_none() {
                    eprintln!(
                        "{}: peer {}… could not be added",
                        proto,
                        p.pubkey.chars().take(8).collect::<String>()
                    );
                }
            }
        }
    }
    with_removed(dump(proto), removed)
}

/// Keys added or taken off per call
const BATCH: usize = 200;

/// `wg set <if> peer A remove peer B remove …`
fn remove_args<'a>(iface: &'a str, keys: &[&'a str]) -> Vec<&'a str> {
    let mut a = vec!["set", iface];
    for k in keys {
        a.extend(["peer", k, "remove"]);
    }
    a
}

/// A WireGuard key: 32 bytes in base64 (44 characters, one `=`)
pub(crate) fn wg_key(k: &str) -> bool {
    k.len() == 44
        && k.ends_with('=')
        && k[..43]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

/// A peer that can go into a config: real keys and an IPv4 address, nothing that could add a line
fn peer_ok(p: &PeerSpec, proto: &str) -> bool {
    let ok = wg_key(&p.pubkey)
        && (p.psk.is_empty() || wg_key(&p.psk))
        && p.ip.parse::<std::net::Ipv4Addr>().is_ok();
    if !ok {
        eprintln!(
            "{}: peer {}… is not valid: not added",
            proto,
            p.pubkey
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .take(8)
                .collect::<String>()
        );
    }
    ok
}

/// The `[Peer]` sections for `wg addconf` (no preshared key line when there is none)
fn peers_conf(peers: &[&PeerSpec]) -> String {
    let mut s = String::new();
    for p in peers {
        s.push_str(&format!("[Peer]\nPublicKey = {}\n", p.pubkey));
        if !p.psk.is_empty() {
            s.push_str(&format!("PresharedKey = {}\n", p.psk));
        }
        s.push_str(&format!("AllowedIPs = {}/32\n\n", p.ip));
    }
    s
}

/// The stats after a sync plus the last counters of the keys it took off (a key still there wins)
fn with_removed(
    mut now: HashMap<String, PeerStat>,
    removed: HashMap<String, PeerStat>,
) -> HashMap<String, PeerStat> {
    for (k, st) in removed {
        now.entry(k).or_insert(st);
    }
    now
}

/// پارامترهای مخفی‌سازی AmneziaWG از فایل کانفیگ سرور
pub fn awg_params() -> Vec<(String, String)> {
    let keys = [
        "Jc", "Jmin", "Jmax", "S1", "S2", "S3", "S4", "H1", "H2", "H3", "H4", "I1", "I2", "I3",
        "I4", "I5",
    ];
    match std::fs::read_to_string("/etc/amnezia/amneziawg/awg0.conf") {
        Ok(t) => interface_params(&t, &keys),
        // no AmneziaWG on this server: nothing to say
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(e) => {
            eprintln!("awg: /etc/amnezia/amneziawg/awg0.conf: {}", e);
            vec![]
        }
    }
}

/// `keys` from the `[Interface]` section of a config (3.85: a `[Peer]` section or a comment no longer adds values)
fn interface_params(conf: &str, keys: &[&str]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    let mut iface = true;
    for line in conf.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.starts_with('[') {
            iface = line.eq_ignore_ascii_case("[interface]");
            continue;
        }
        if !iface {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            if keys.contains(&k) && !out.iter().any(|(x, _)| x == k) {
                out.push((k.to_string(), v.trim().to_string()));
            }
        }
    }
    out
}

#[cfg(test)]
mod ep_tests {
    use super::*;

    #[test]
    fn two_devices_on_one_key_keep_changing_its_address() {
        let k = "KEYTEST2DEV";
        for (i, at) in [
            "1.1.1.1:1000",
            "2.2.2.2:2000",
            "1.1.1.1:1000",
            "2.2.2.2:2000",
        ]
        .iter()
        .enumerate()
        {
            note_endpoints("wg", &format!("{}\t{}\n", k, at), 1000 + i as i64 * 2);
        }
        let tr = tracks().lock().unwrap();
        let t = tr.get(&("wg".to_string(), k.to_string())).unwrap();
        assert_eq!(t.eps.len(), 2);
        assert_eq!(t.flips.len(), 3);
    }

    #[test]
    fn a_removed_key_reports_its_last_counters() {
        let cur: HashMap<String, PeerStat> = [(
            "A".to_string(),
            PeerStat {
                rx: 5,
                tx: 6,
                handshake: 99,
                ..Default::default()
            },
        )]
        .into_iter()
        .collect();
        let gone: HashMap<String, PeerStat> = [
            (
                "A".to_string(),
                PeerStat {
                    rx: 1,
                    ..Default::default()
                },
            ),
            (
                "B".to_string(),
                PeerStat {
                    rx: 700,
                    tx: 800,
                    ..Default::default()
                },
            ),
        ]
        .into_iter()
        .collect();
        let m = with_removed(cur, gone);
        assert_eq!((m["A"].rx, m["A"].handshake), (5, 99));
        assert_eq!((m["B"].rx, m["B"].tx, m["B"].handshake), (700, 800, 0));
    }

    #[test]
    fn peers_go_in_and_out_in_batches_and_a_bad_one_never_reaches_the_config() {
        let k = |c: char| format!("{}=", c.to_string().repeat(43));
        let good = PeerSpec {
            pubkey: k('A'),
            psk: k('B'),
            ip: "10.66.0.2".into(),
        };
        let nopsk = PeerSpec {
            pubkey: k('C'),
            psk: String::new(),
            ip: "10.66.0.3".into(),
        };
        let conf = peers_conf(&[&good, &nopsk]);
        assert_eq!(conf.matches("[Peer]").count(), 2);
        assert_eq!(conf.matches("PresharedKey").count(), 1);
        assert!(conf.contains("AllowedIPs = 10.66.0.3/32"));
        // a key or address that would add a line (another peer, an endpoint) is refused
        for bad in [
            PeerSpec {
                pubkey: format!("{}\nEndpoint = 1.2.3.4:5", k('A')),
                ..good.clone()
            },
            PeerSpec {
                psk: format!("{}\n[Peer]", k('B')),
                ..good.clone()
            },
            PeerSpec {
                ip: "10.66.0.2/0".into(),
                ..good.clone()
            },
            PeerSpec {
                pubkey: "short=".into(),
                ..good.clone()
            },
        ] {
            assert!(!peer_ok(&bad, "wg"));
        }
        assert!(peer_ok(&good, "wg") && peer_ok(&nopsk, "wg"));
        assert_eq!(
            remove_args("wg0", &["K1", "K2"]),
            vec!["set", "wg0", "peer", "K1", "remove", "peer", "K2", "remove"]
        );
    }

    #[test]
    fn keys_are_the_ones_the_wg_tool_would_make() {
        // the pair of WireGuard's own quick start
        let k = crate::util::b64decode("yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=").unwrap();
        let k: [u8; 32] = k.try_into().unwrap();
        let p = x25519_dalek::x25519(k, x25519_dalek::X25519_BASEPOINT_BYTES);
        assert_eq!(
            crate::util::b64(&p),
            "HIgo9xNzJMWLKASShiTqIybxZ0U3wGLiUeJ1PKf8ykw="
        );
        let (a, b) = (genkey(), genkey());
        assert_ne!(a, b);
        for x in [&a.0, &a.1, &genpsk()] {
            assert_eq!(crate::util::b64decode(x).map(|v| v.len()), Some(32));
        }
        // clamped like the tool does
        let raw = crate::util::b64decode(&a.0).unwrap();
        assert!(raw[0] & 7 == 0 && raw[31] & 0xc0 == 0x40);
    }

    #[test]
    fn only_the_interface_section_gives_obfuscation_values() {
        let conf = "[Interface]\nPrivateKey = x\nJc = 4 # junk count\n# S1 = 99\nS1 = 15\nH1=7\n\n[Peer]\nJc = 100\nS2 = 9\n";
        let got = interface_params(conf, &["Jc", "S1", "S2", "H1"]);
        assert_eq!(
            got,
            vec![
                ("Jc".to_string(), "4".to_string()),
                ("S1".to_string(), "15".to_string()),
                ("H1".to_string(), "7".to_string())
            ]
        );
    }
}
