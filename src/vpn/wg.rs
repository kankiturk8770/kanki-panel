//! WireGuard and AmneziaWG on a server, through their own tools (`wg`, `awg`): the users' keys, what they moved, and from
//! which addresses each key is used
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};

pub const WG_IF: &str = "wg0";
pub const AWG_IF: &str = "awg0";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
    /// the addresses data came from with this key in the last minute, oldest first (an older node sends none)
    #[serde(default)]
    pub eps: Vec<Ep>,
    /// how many times the key's address changed in the last minute: one device that changes network
    /// changes it once, two devices with the same config keep taking it from each other
    #[serde(default)]
    pub flips: u32,
    /// seconds since data last came with this key (4.3; None = an older node, or nothing came since the node started)
    #[serde(default)]
    pub idle: Option<i64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Ep {
    pub at: String,
    pub first: i64,
    pub last: i64,
}

/// What the node saw of one key
#[derive(Default)]
struct Track {
    eps: Vec<Ep>,
    cur: String,
    flips: std::collections::VecDeque<i64>,
    rx: i64,
    /// when data last came (0 = not since the node started)
    last: i64,
    /// the key was in the last reading
    seen: i64,
}

fn tracks() -> std::sync::MutexGuard<'static, HashMap<(String, String), Track>> {
    static T: std::sync::OnceLock<std::sync::Mutex<HashMap<(String, String), Track>>> =
        std::sync::OnceLock::new();
    T.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Every 2 seconds: from which address each key sends, and when it last did
fn start_sampler() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::thread::spawn(|| loop {
            for proto in ["wg", "awg"] {
                let (t, i) = tool(proto);
                // (the kernel lists every interface there: no program is started for one that is not up)
                if std::path::Path::new("/sys/class/net").join(i).exists() {
                    let out = run(t, &["show", i, "dump"], None).unwrap_or_default();
                    note(proto, &rows(&out), crate::util::now());
                }
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        });
    });
}

/// A key as `wg show <if> dump` prints it
struct Row<'a> {
    key: &'a str,
    psk: &'a str,
    at: &'a str,
    ips: &'a str,
    handshake: i64,
    rx: i64,
    tx: i64,
}

fn rows(dump: &str) -> Vec<Row<'_>> {
    dump.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let n = |i: usize| f.get(i).and_then(|x| x.parse().ok()).unwrap_or(0);
            // (none) stands for nothing
            let s = |i: usize| f.get(i).copied().filter(|x| *x != "(none)").unwrap_or("");
            (f.len() >= 7).then(|| Row {
                key: f[0],
                psk: s(1),
                at: s(2),
                ips: s(3),
                handshake: n(4),
                rx: n(5),
                tx: n(6),
            })
        })
        .collect()
}

/// 4.3: an address counts when data came from it (the kernel names a key's last address for ever, also when nobody is
/// there any more)
fn note(proto: &str, rows: &[Row], now: i64) {
    let mut tr = tracks();
    for r in rows {
        let new = !tr.contains_key(&(proto.to_string(), r.key.to_string()));
        let t = tr
            .entry((proto.to_string(), r.key.to_string()))
            .or_default();
        t.seen = now;
        let came = r.rx > t.rx || (r.rx > 0 && r.rx < t.rx);
        t.rx = r.rx;
        if new || !came {
            // (the first reading does not say when it came)
            if new {
                t.cur = r.at.to_string();
            }
            continue;
        }
        t.last = now;
        if r.at.is_empty() {
            continue;
        }
        if t.cur != r.at {
            if !t.cur.is_empty() {
                t.flips.push_back(now);
            }
            t.cur = r.at.to_string();
        }
        match t.eps.iter_mut().find(|e| e.at == r.at) {
            Some(e) => e.last = now,
            None => t.eps.push(Ep {
                at: r.at.to_string(),
                first: now,
                last: now,
            }),
        }
    }
    tr.retain(|(p, _), t| p != proto || t.seen == now);
    for t in tr.values_mut() {
        t.eps.retain(|e| now - e.last < 60);
        while t.flips.front().is_some_and(|f| now - f >= 60) {
            t.flips.pop_front();
        }
    }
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

/// Runs one of the tools: what it wrote, or what it said when it failed. Secrets go on stdin, never on its command line.
pub(crate) fn tool_run(cmd: &str, args: &[&str], stdin: Option<&str>) -> Result<String, String> {
    let mut c = Command::new(cmd);
    c.args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut ch = c.spawn().map_err(|e| format!("{}: {}", cmd, e))?;
    // the pipe is closed when `i` goes, so the tool sees the end of its input (one that stopped reading says why below)
    let sent = match (stdin, ch.stdin.take()) {
        (Some(s), Some(mut i)) => i.write_all(s.as_bytes()),
        _ => Ok(()),
    };
    let out = ch
        .wait_with_output()
        .map_err(|e| format!("{}: {}", cmd, e))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(format!("{}: {}", cmd, crate::sys::last_line(&said)));
    }
    sent.map_err(|e| format!("{}: {}", cmd, e))?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// … and nothing when it failed (no such interface, no such tool)
fn run(cmd: &str, args: &[&str], stdin: Option<&str>) -> Option<String> {
    tool_run(cmd, args, stdin).ok()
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

/// The interface of a core
pub fn iface(proto: &str) -> &'static str {
    tool(proto).1
}

pub fn iface_pub(proto: &str) -> String {
    let (t, i) = tool(proto);
    run(t, &["show", i, "public-key"], None).unwrap_or_default()
}

pub fn listen_port(proto: &str) -> String {
    let (t, i) = tool(proto);
    run(t, &["show", i, "listen-port"], None).unwrap_or_default()
}

/// How many keys the interface has (None = it is not up)
pub fn peers(proto: &str) -> Option<usize> {
    let (t, i) = tool(proto);
    run(t, &["show", i, "peers"], None).map(|out| out.lines().count())
}

/// What every key moved, and what the node saw of it
fn stats(proto: &str, rows: &[Row], now: i64) -> HashMap<String, PeerStat> {
    let tr = tracks();
    rows.iter()
        .map(|r| {
            let t = tr.get(&(proto.to_string(), r.key.to_string()));
            let mut eps = t.map(|t| t.eps.clone()).unwrap_or_default();
            eps.sort_by_key(|e| e.first);
            let st = PeerStat {
                rx: r.rx,
                tx: r.tx,
                handshake: r.handshake,
                eps,
                flips: t.map_or(0, |t| t.flips.len() as u32),
                idle: t.filter(|t| t.last > 0).map(|t| (now - t.last).max(0)),
            };
            (r.key.to_string(), st)
        })
        .collect()
}

/// Makes the interface's keys exactly the wanted ones and says what every key moved (a key taken off is in it too, with
/// its last counters and no handshake, so its last traffic counts)
pub fn apply(proto: &str, desired: &[PeerSpec]) -> HashMap<String, PeerStat> {
    start_sampler();
    let (t, i) = tool(proto);
    let dump = || run(t, &["show", i, "dump"], None);
    // not here, or not up
    let Some(before) = dump() else {
        return HashMap::new();
    };
    let current = rows(&before);
    let want: HashMap<&str, &PeerSpec> = desired.iter().map(|p| (p.pubkey.as_str(), p)).collect();
    // 4.3: also a key whose address or preshared key is another one now (it was left as it was, and nothing worked with it)
    let gone: Vec<&str> = current
        .iter()
        .filter(|r| !want.get(r.key).is_some_and(|p| same_peer(r, p)))
        .map(|r| r.key)
        .collect();
    let mut removed = stats(proto, &current, 0);
    removed.retain(|k, _| gone.contains(&k.as_str()));
    for st in removed.values_mut() {
        *st = PeerStat {
            rx: st.rx,
            tx: st.tx,
            ..Default::default()
        };
    }
    // 3.85: many keys per call (one process per key took minutes on a server with thousands of users)
    for chunk in gone.chunks(BATCH) {
        if run(t, &remove_args(i, chunk), None).is_none() {
            // a key still there stays in the stats below and is taken off on the next round
            eprintln!("{}: {} peer(s) could not be taken off", proto, chunk.len());
        }
    }
    let here: std::collections::HashSet<&str> = current
        .iter()
        .map(|r| r.key)
        .filter(|k| !gone.contains(k))
        .collect();
    let new: Vec<&PeerSpec> = desired
        .iter()
        .filter(|p| !here.contains(p.pubkey.as_str()))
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
    let now = crate::util::now();
    let after = dump().unwrap_or_default();
    with_removed(stats(proto, &rows(&after), now), removed)
}

/// The peer on the interface is the wanted one
fn same_peer(r: &Row, p: &PeerSpec) -> bool {
    r.psk == p.psk && r.ips == format!("{}/32", p.ip)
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

/// AmneziaWG's parameters from the server's config file
pub fn awg_params() -> Vec<(String, String)> {
    let keys: Vec<&str> = crate::awgconf::PARAMS.iter().map(|d| d.key).collect();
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
pub(crate) fn interface_params(conf: &str, keys: &[&str]) -> Vec<(String, String)> {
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

    fn dump(key: &str, at: &str, rx: i64) -> String {
        format!(
            "private\tpublic\t51820\toff\n{}\t(none)\t{}\t10.66.0.9/32\t1700000000\t{}\t500\toff\n",
            key, at, rx
        )
    }

    #[test]
    fn two_devices_on_one_key_keep_changing_its_address() {
        let k = "KEYTEST2DEV";
        let (a, b) = ("1.1.1.1:1000", "2.2.2.2:2000");
        let see = |at: &str, rx: i64, now: i64| {
            let d = dump(k, at, rx);
            note("t1", &rows(&d), now);
            stats("t1", &rows(&d), now).remove(k).unwrap()
        };
        // what is there when the node starts says nothing of when it came
        assert_eq!(see(a, 100, 1000).idle, None);
        see(a, 200, 1002);
        see(b, 300, 1004);
        see(a, 400, 1006);
        let st = see(b, 500, 1008);
        assert_eq!((st.eps.len(), st.flips, st.idle), (2, 3, Some(0)));
        assert_eq!((st.eps[0].at.as_str(), st.eps[0].first), (a, 1002));
        // both are gone: the kernel still names the last address, but nothing comes
        let st = see(b, 500, 1040);
        assert_eq!(st.idle, Some(32));
        assert_eq!(st.eps.iter().map(|e| e.last).max(), Some(1008));
        assert!(see(b, 500, 1070).eps.is_empty());
        // a key that was taken off leaves nothing behind
        note("t1", &[], 1072);
        assert_eq!(see(b, 600, 1074).idle, None);
    }

    #[test]
    fn a_key_with_another_address_or_secret_is_put_right() {
        let k = |c: char| format!("{}=", c.to_string().repeat(43));
        let d = format!(
            "x\ty\t1\toff\n{}\t{}\t(none)\t10.66.0.9/32\t0\t0\t0\toff\nshort line\n",
            k('A'),
            k('B')
        );
        let r = rows(&d);
        assert_eq!((r.len(), r[0].at), (1, ""));
        let p = PeerSpec {
            pubkey: k('A'),
            psk: k('B'),
            ip: "10.66.0.9".into(),
        };
        assert!(same_peer(&r[0], &p));
        for other in [
            PeerSpec {
                ip: "10.66.0.90".into(),
                ..p.clone()
            },
            PeerSpec {
                psk: String::new(),
                ..p.clone()
            },
        ] {
            assert!(!same_peer(&r[0], &other));
        }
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
