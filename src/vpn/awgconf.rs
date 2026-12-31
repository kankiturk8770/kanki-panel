//! AmneziaWG's own parameters, all of them (generations 1, 2 and 3.1): what each may be, which ones a server and its
//! users must share, a new set for a server, and putting one into a running server.
//!
//! Shared ones live in the server's `awg0.conf` and reach every config made for it; changing one makes every config made
//! before useless, so nothing here changes them by itself. The user's own ones (junk, signature packets, timings) are the
//! panel's settings: a config with other values talks to the same server.
use crate::awgsign::{MAX_PACKET, MAX_TAG};
use rand::Rng;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// What a value looks like
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// a whole number
    Num(u32, u32),
    /// `x` or `x-y`
    Range(u32, u32),
    /// tags of a signature packet: `<b 0x…>`, `<r n>`, `<rd n>`, `<rc n>`, `<t>`
    Packet,
    /// 32 bytes in base64
    Key,
    /// `on` or `off`
    Switch,
}

pub struct Def {
    pub key: &'static str,
    /// the AmneziaWG generation that brought it
    pub gen: u8,
    /// the server and its users must have the same value
    pub shared: bool,
    kind: Kind,
}

const fn def(key: &'static str, gen: u8, shared: bool, kind: Kind) -> Def {
    Def {
        key,
        gen,
        shared,
        kind,
    }
}

/// Header values a message may start with. 1 to 4 are WireGuard's own: only together, and hidden (`check_set`)
const HEADER: Kind = Kind::Range(1, 2_147_483_647);
/// The first header value that is not WireGuard's own
const FIRST_OWN: u32 = 5;

/// Every parameter, in the order a config lists them. The limits are AmneziaWG's own: a padded message stays within a
/// packet of 1280 bytes (a handshake is 148 + S1, its answer 92 + S2, a cookie 64 + S3); S4 is in front of every data
/// packet, so it is kept small.
pub const PARAMS: &[Def] = &[
    def("Jc", 1, false, Kind::Num(0, 128)),
    def("Jmin", 1, false, Kind::Num(0, 1280)),
    def("Jmax", 1, false, Kind::Num(0, 1280)),
    def("S1", 1, true, Kind::Num(0, 1132)),
    def("S2", 1, true, Kind::Num(0, 1188)),
    def("S3", 2, true, Kind::Num(0, 1216)),
    def("S4", 2, true, Kind::Num(0, 64)),
    def("H1", 1, true, HEADER),
    def("H2", 1, true, HEADER),
    def("H3", 1, true, HEADER),
    def("H4", 1, true, HEADER),
    def("I1", 2, false, Kind::Packet),
    def("I2", 2, false, Kind::Packet),
    def("I3", 2, false, Kind::Packet),
    def("I4", 2, false, Kind::Packet),
    def("I5", 2, false, Kind::Packet),
    def("HeaderProtectionKey", 3, true, Kind::Key),
    def("RandomTrailers", 3, true, Kind::Switch),
    def("DisableCookies", 3, false, Kind::Switch),
    def("ContentPaddingAddition", 3, false, Kind::Range(0, 200)),
    def("RekeyAfterTime", 3, false, Kind::Range(10, 3600)),
    def("RekeyTimeout", 3, false, Kind::Range(1, 60)),
    def("RejectAfterTime", 3, false, Kind::Range(30, 7200)),
    def("KeepaliveTimeout", 3, false, Kind::Range(1, 300)),
    def("MaxHandshakeAttempts", 3, false, Kind::Range(1, 200)),
];

pub fn find(key: &str) -> Option<&'static Def> {
    PARAMS.iter().find(|d| d.key == key)
}

fn number(v: &str, lo: u32, hi: u32) -> Option<u32> {
    v.parse().ok().filter(|n| (lo..=hi).contains(n))
}

/// `x` or `x-y` within the limits
fn range(v: &str, lo: u32, hi: u32) -> Option<(u32, u32)> {
    let (a, b) = v.split_once('-').unwrap_or((v, v));
    let (a, b) = (number(a.trim(), lo, hi)?, number(b.trim(), lo, hi)?);
    (a <= b).then_some((a, b))
}

/// How long the packet of these tags is (None = not a signature packet)
fn packet_len(v: &str) -> Option<usize> {
    let (mut n, mut rest) = (0usize, v.trim());
    while !rest.is_empty() {
        let (tag, after) = rest.strip_prefix('<')?.split_once('>')?;
        n = n.checked_add(match tag.split_once(' ') {
            None if tag == "t" => 4,
            Some(("b", hex)) => {
                let h = hex.trim().strip_prefix("0x")?;
                let ok = !h.is_empty() && h.len() % 2 == 0;
                (ok && h.bytes().all(|c| c.is_ascii_hexdigit())).then_some(h.len() / 2)?
            }
            Some(("r" | "rd" | "rc", len)) => number(len.trim(), 1, MAX_TAG as u32)? as usize,
            _ => return None,
        })?;
        rest = after;
    }
    (1..=MAX_PACKET).contains(&n).then_some(n)
}

/// Why `v` cannot be the value of `key` (it goes into a config: nothing that could add a line)
pub fn check(key: &str, v: &str) -> Result<(), String> {
    let Some(d) = find(key) else {
        return Err(format!("{} is not an AmneziaWG parameter", key));
    };
    let (ok, want) = match d.kind {
        Kind::Num(lo, hi) => (
            number(v, lo, hi).is_some(),
            format!("a number from {} to {}", lo, hi),
        ),
        Kind::Range(lo, hi) => (
            range(v, lo, hi).is_some(),
            format!("a number or a range (x-y) from {} to {}", lo, hi),
        ),
        Kind::Packet => (
            packet_len(v).is_some(),
            format!(
                "tags like <b 0x01ff><r 16><rd 4><rc 4><t>, each at most {} and together {} bytes",
                MAX_TAG, MAX_PACKET
            ),
        ),
        Kind::Key => (
            crate::wg::wg_key(v),
            "a key (32 bytes in base64)".to_string(),
        ),
        Kind::Switch => (matches!(v, "on" | "off"), "on or off".to_string()),
    };
    if ok {
        Ok(())
    } else {
        Err(format!("{}: {}", key, want))
    }
}

/// A set of parameters by name
pub type Set = BTreeMap<String, String>;

/// Why these values cannot stand together
pub fn check_set(s: &Set) -> Result<(), String> {
    for (k, v) in s {
        check(k, v)?;
    }
    let num = |k: &str| s.get(k).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    if (s.contains_key("Jmin") || s.contains_key("Jmax")) && num("Jmin") > num("Jmax") {
        return Err("Jmin: not above Jmax".into());
    }
    // padded messages of the same length give the kind away that the headers hide
    let lens = [
        ("S1", 148 + num("S1")),
        ("S2", 92 + num("S2")),
        ("S3", 64 + num("S3")),
    ];
    for (i, (a, x)) in lens.iter().enumerate() {
        for (b, y) in lens.iter().skip(i + 1) {
            if x == y && num(a) + num(b) > 0 {
                return Err(format!(
                    "{} and {}: these make two kinds of messages the same length",
                    a, b
                ));
            }
        }
    }
    let hs: Vec<(&str, (u32, u32))> = ["H1", "H2", "H3", "H4"]
        .into_iter()
        .filter_map(|k| Some((k, range(s.get(k)?, 1, u32::MAX)?)))
        .collect();
    for (i, (a, x)) in hs.iter().enumerate() {
        for (b, y) in hs.iter().skip(i + 1) {
            if x.0 <= y.1 && y.0 <= x.1 {
                return Err(format!(
                    "{} and {}: they may not have a value in common",
                    a, b
                ));
            }
        }
    }
    if !hs.is_empty() && hs.len() != 4 {
        return Err("H1 to H4: all four or none".into());
    }
    // WireGuard's own values show what the packets are, unless the header itself is hidden: then AmneziaWG wants them
    let own = hs.iter().zip(1u32..).all(|(h, n)| h.1 == (n, n));
    if hs.iter().any(|(_, h)| h.0 < FIRST_OWN) && !(own && s.contains_key("HeaderProtectionKey")) {
        return Err(
            "H1 to H4: from 5 up (or exactly 1, 2, 3 and 4 with a HeaderProtectionKey)".into(),
        );
    }
    // amneziawg-go loses 3 to 8 % of the packets with the two together; none with single values
    if s.get("RandomTrailers").map(String::as_str) == Some("on")
        && hs.iter().any(|(_, h)| h.0 < h.1)
    {
        return Err(
            "RandomTrailers: requires single H1 to H4 values (ranges cause packet loss)".into(),
        );
    }
    if s.contains_key("HeaderProtectionKey") && ["S1", "S2", "S3", "S4"].iter().any(|k| num(k) < 12)
    {
        return Err("HeaderProtectionKey: S1 to S4 must each be 12 or more".into());
    }
    Ok(())
}

/// The newest generation there is
pub const NEWEST: u8 = 3;

/// The generation an app must know to use this set (1 = every AmneziaWG app there is)
pub fn generation(s: &Set) -> u8 {
    s.iter()
        .filter(|(_, v)| !matches!(v.as_str(), "" | "0" | "off"))
        .filter_map(|(k, v)| {
            let d = find(k)?;
            // a header range came with the second one
            let ranged = d.gen == 1 && matches!(d.kind, Kind::Range(..)) && v.contains('-');
            Some(if ranged { 2 } else { d.gen })
        })
        .max()
        .unwrap_or(1)
}

/// What the third generation adds to a server's set, as AmneziaVPN itself sets its servers up (5.1): the kind of a message
/// is hidden with a key (its header is WireGuard's own then), every message has a random length, no cookie answers a
/// stranger who tries the port, and nothing comes at fixed times
const THIRD: &[(&str, &str)] = &[
    ("H1", "1"),
    ("H2", "2"),
    ("H3", "3"),
    ("H4", "4"),
    ("RandomTrailers", "on"),
    // the random length of what customers send and get, bounded: with the trailers alone a bare acknowledgement grows to half
    // a full packet, which came off the customer's volume (25 MB counted as 28.4). The handshake keeps its long trailers.
    ("ContentPaddingAddition", "0-64"),
    ("DisableCookies", "on"),
    ("RekeyAfterTime", "100-120"),
    ("RekeyTimeout", "3-7"),
    ("RejectAfterTime", "150-180"),
    ("KeepaliveTimeout", "5-15"),
    ("MaxHandshakeAttempts", "15-20"),
];

/// `S4` of a new set, the bytes in front of every data packet: at most what leaves a config of 1280 whole in an AmneziaWG
/// tunnel of the default size (`tunnelapi::AWG_MTU`: 1280 + 60 + 20). Up to 24 (4.6.7) cut every full packet there in two
const DATA_PAD: std::ops::RangeInclusive<u32> = 12..=20;

/// A new set of the shared values (and the server's junk) for a server whose apps know generation `gen`
pub fn fresh(gen: u8) -> Set {
    let mut r = rand::thread_rng();
    let mut s = Set::new();
    let mut put = |k: &str, v: String| {
        s.insert(k.to_string(), v);
    };
    if gen >= 3 {
        put("Jc", r.gen_range(4..=6).to_string());
        put("Jmin", r.gen_range(10..=40).to_string());
        put("Jmax", r.gen_range(60..=200).to_string());
        // the same in front of every message (AmneziaWG's advice with random lengths: the kind is told apart at once), and
        // small, as it is in front of every data packet too; its first 12 bytes make the hidden header
        let pad = r.gen_range(DATA_PAD).to_string();
        for k in ["S1", "S2", "S3", "S4"] {
            put(k, pad.clone());
        }
        put("HeaderProtectionKey", crate::wg::genpsk());
        for (k, v) in THIRD {
            put(k, v.to_string());
        }
        return s;
    }
    put("Jc", r.gen_range(3..=6).to_string());
    put("Jmin", "40".into());
    put("Jmax", "70".into());
    // a handshake (148 + S1) and its answer (92 + S2) never get the same length
    let s1 = r.gen_range(15..=60);
    let s2 = loop {
        let x = r.gen_range(61..=110);
        if x != s1 + 56 {
            break x;
        }
    };
    put("S1", s1.to_string());
    put("S2", s2.to_string());
    if gen >= 2 {
        // a cookie is never as long as an answer (64 + 160 > 92 + 110) nor as a handshake (148 + 60)
        put("S3", r.gen_range(160..=200).to_string());
        put("S4", r.gen_range(DATA_PAD).to_string());
    }
    for i in 0..4u32 {
        // a quarter of the numbers for each, so no two can meet
        let (from, to) = (i * 500_000_000 + 100_000, (i + 1) * 500_000_000 - 1);
        let a = r.gen_range(from..=to - 60_000_000);
        let v = if gen >= 2 {
            format!("{}-{}", a, a + r.gen_range(1_000_000..=50_000_000))
        } else {
            a.to_string()
        };
        put(&format!("H{}", i + 1), v);
    }
    s
}

/// The newest generation this machine's AmneziaWG takes (0 = it takes none now)
fn newest() -> u8 {
    (1..=NEWEST)
        .rev()
        .find(|gen| try_out(&fresh(*gen)).is_ok())
        .unwrap_or(0)
}

/// The values a server starts with (`kanki-panel awg-values`, for the installer), as config lines: of the newest generation
/// its AmneziaWG takes, of the first when none can be tried yet (its module needs a reboot)
pub fn first_values() -> String {
    lines(&fresh(newest().max(1))).join("\n")
}

// ------------------------------------------------------------------ on a server

const CONF: &str = "/etc/amnezia/amneziawg/awg0.conf";
/// An interface that carries nobody: new values are tried on it first
const TRY_IF: &str = "kanki-try";

/// `conf` with exactly these parameters in its `[Interface]` section: every AmneziaWG parameter that was there goes
fn with_params(conf: &str, s: &Set) -> Option<String> {
    let mut out: Vec<String> = vec![];
    let (mut iface, mut done) = (false, false);
    for line in conf.lines() {
        let l = line.split('#').next().unwrap_or("").trim();
        if l.starts_with('[') {
            iface = l.eq_ignore_ascii_case("[interface]");
            out.push(line.to_string());
            if iface && !done {
                out.extend(lines(s));
                done = true;
            }
            continue;
        }
        let ours = l
            .split_once('=')
            .is_some_and(|(k, _)| find(k.trim()).is_some());
        if !(iface && ours) {
            out.push(line.to_string());
        }
    }
    done.then(|| out.join("\n") + "\n")
}

/// The set as config lines, in AmneziaWG's order
pub fn lines(s: &Set) -> Vec<String> {
    PARAMS
        .iter()
        .filter_map(|d| Some(format!("{} = {}", d.key, s.get(d.key)?)))
        .collect()
}

/// Does the interface have these values? (`awg showconf` leaves out what is not set)
fn has(shown: &str, s: &Set) -> bool {
    let all: Vec<&str> = PARAMS.iter().map(|d| d.key).collect();
    let is: Set = crate::wg::interface_params(shown, &all)
        .into_iter()
        .collect();
    // (a header that was never set is WireGuard's own number, shown by some versions and left out by others)
    let own = |k: &str, v: &str| k.strip_prefix('H').is_some_and(|n| n == v);
    let value = |of: &Set, k: &str| {
        of.get(k)
            .filter(|v| !matches!(v.as_str(), "" | "0" | "off") && !own(k, v))
            .cloned()
    };
    PARAMS.iter().all(|d| value(s, d.key) == value(&is, d.key))
}

fn awg(args: &[&str], stdin: Option<&str>) -> Result<String, String> {
    crate::wg::tool_run("awg", args, stdin)
}

/// Puts the values on interface `dev` while it runs; what runs then is what was asked for, or an error
fn put_on(dev: &str, s: &Set) -> Result<(), String> {
    let conf = format!("[Interface]\n{}\n", lines(s).join("\n"));
    awg(&["addconf", dev, "/dev/stdin"], Some(&conf))?;
    if has(&awg(&["showconf", dev], None)?, s) {
        Ok(())
    } else {
        Err("this server's AmneziaWG does not know all of these values (update it first)".into())
    }
}

/// Would this server's AmneziaWG take the values? Tried on an interface of its own that is gone again afterwards.
fn try_out(s: &Set) -> Result<(), String> {
    let ip = |args: &[&str]| crate::sys::run("ip", args, 15);
    // one left by a program that was stopped in between
    ip(&["link", "del", "dev", TRY_IF]);
    let (ok, out) = ip(&["link", "add", "dev", TRY_IF, "type", "amneziawg"]);
    if !ok {
        return Err(format!(
            "no test interface: {}",
            crate::sys::last_line(&out)
        ));
    }
    let r = put_on(TRY_IF, s);
    let (gone, out) = ip(&["link", "del", "dev", TRY_IF]);
    if !gone {
        eprintln!("awg: {}: {}", TRY_IF, crate::sys::last_line(&out));
    }
    r
}

/// Which AmneziaWG runs on this server: the module that is loaded, and when its tool was installed
fn build() -> String {
    let module = std::fs::read_to_string("/sys/module/amneziawg/srcversion").unwrap_or_default();
    let tool = ["/usr/bin/awg", "/usr/local/bin/awg"]
        .iter()
        .find_map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    format!("{} {:?}", module.trim(), tool)
}

/// The newest generation this server's AmneziaWG takes (0 = there is none). Asked again only when another version of it
/// runs: it makes an interface for a moment.
pub fn level() -> u8 {
    static LEVEL: Mutex<Option<(String, u8)>> = Mutex::new(None);
    if !installed() {
        return 0;
    }
    // (held while it is asked: two at once would take each other's interface away)
    let mut known = LEVEL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, level)) = known.as_ref().filter(|(b, _)| *b == build()) {
        return *level;
    }
    let level = newest();
    // (after the question: the first interface loads the module)
    *known = Some((build(), level));
    level
}

/// Is AmneziaWG set up on this server?
pub fn installed() -> bool {
    std::path::Path::new(CONF).exists()
}

/// New values for this server: checked, tried out, written into its config and put on the running interface. The users'
/// keys stay; every config made with other shared values stops working. Blocking.
pub fn apply(s: &Set) -> Result<(), String> {
    check_set(s)?;
    let old = std::fs::read_to_string(CONF).map_err(|e| format!("{}: {}", CONF, e))?;
    let new = with_params(&old, s).ok_or("its config has no [Interface]")?;
    try_out(s)?;
    crate::util::write_private(&format!("{}.before", CONF), &old)
        .and_then(|_| crate::util::write_private(CONF, &new))
        .map_err(|e| format!("{}: {}", CONF, e))?;
    if put_on(crate::wg::AWG_IF, s).is_ok() {
        return Ok(());
    }
    // a value that was there and is not wanted any more only goes with the interface; the panel's next sync brings the
    // keys back, and this program puts them back at once
    let (ok, out) = crate::sys::run("systemctl", &["restart", "awg-quick@awg0"], 60);
    if ok {
        return Ok(());
    }
    crate::util::write_private(CONF, &old).map_err(|e| format!("{}: {}", CONF, e))?;
    let (back, _) = crate::sys::run("systemctl", &["restart", "awg-quick@awg0"], 60);
    Err(format!(
        "AmneziaWG did not start with them ({}); its previous values are back{}",
        crate::sys::last_line(&out),
        if back {
            ""
        } else {
            ", but it does not start with those either"
        }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(v: &[(&str, &str)]) -> Set {
        v.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn a_new_set_is_always_one_that_can_stand() {
        for gen in 1..=3u8 {
            for _ in 0..300 {
                let s = fresh(gen);
                assert_eq!(check_set(&s), Ok(()), "{:?}", s);
                assert_eq!(generation(&s), gen, "{:?}", s);
                assert_eq!(s.contains_key("S4"), gen >= 2);
                assert_eq!(s.contains_key("HeaderProtectionKey"), gen >= 3);
                assert_eq!(s.contains_key("RandomTrailers"), gen >= 3);
                // through an AmneziaWG tunnel a config of 1280 still goes whole
                let pad = s.get("S4").map_or(0, |v| v.parse().unwrap());
                let around = crate::mtu::overhead("awg", pad).unwrap();
                let (_, fits) = crate::mtu::safe(crate::tunnelapi::AWG_MTU, around);
                assert!(fits, "generation {}: S4 = {}", gen, pad);
            }
        }
    }

    #[test]
    fn values_that_break_a_config_or_a_server_are_refused() {
        for (k, good) in [
            ("Jc", "0"),
            ("H1", "5"),
            ("H1", "1000-2000"),
            ("I1", "<b 0xc300ff><r 16><rd 4><rc 4><t>"),
            ("RandomTrailers", "on"),
            ("ContentPaddingAddition", "0-60"),
        ] {
            assert_eq!(check(k, good), Ok(()), "{} {}", k, good);
        }
        for (k, bad) in [
            ("Jc", "129"),
            ("Jc", "-1"),
            ("Jc", "4\nPostUp = x"),
            ("H1", "0"),
            ("H1", "20-10"),
            ("H1", "1-2-3"),
            ("S1", "1133"),
            ("I1", ""),
            ("I1", "<b 0xabc>"),
            ("I1", "<b abcd>"),
            ("I1", "<r 0>"),
            ("I1", "<r 1001>"),
            ("I1", "<r 1000><r 201>"),
            ("I1", "<x 5>"),
            ("I1", "<t> <t>"),
            ("I1", "<b 0x00>\nPostUp = x"),
            ("RandomTrailers", "yes"),
            ("HeaderProtectionKey", "short="),
            ("PostUp", "x"),
        ] {
            assert!(check(k, bad).is_err(), "{} {:?}", k, bad);
        }
    }

    #[test]
    fn values_that_cannot_stand_together_are_refused() {
        let h = [("H1", "5"), ("H2", "6"), ("H3", "7"), ("H4", "8-20")];
        assert_eq!(check_set(&set(&h)), Ok(()));
        assert_eq!(check_set(&Set::new()), Ok(()));
        for bad in [
            &[("H1", "5"), ("H2", "6"), ("H3", "7"), ("H4", "6-20")][..],
            &[("H1", "5")],
            &[("S1", "15"), ("S2", "71")],
            &[("S1", "10"), ("S3", "94")],
            &[("Jmin", "80"), ("Jmax", "70")],
        ] {
            assert!(check_set(&set(bad)).is_err(), "{:?}", bad);
        }
        let mut s = fresh(3);
        s.insert("S4".into(), "11".into());
        assert!(check_set(&s).unwrap_err().contains("12 or more"));
    }

    /// Together they lose 3 to 8 % of the packets
    #[test]
    fn random_trailers_only_stand_with_single_headers() {
        let with = |trailers: &str, h: [&str; 4]| {
            let mut s = set(&[("S1", "15"), ("S2", "80"), ("RandomTrailers", trailers)]);
            for (i, v) in h.iter().enumerate() {
                s.insert(format!("H{}", i + 1), v.to_string());
            }
            check_set(&s)
        };
        for i in 0..4 {
            let mut h = ["10", "20", "30", "40"];
            assert_eq!(with("on", h), Ok(()));
            h[i] = ["10-19", "20-29", "30-39", "40-49"][i];
            assert_eq!(with("off", h), Ok(()), "{:?}", h);
            assert!(
                with("on", h).unwrap_err().starts_with("RandomTrailers:"),
                "{:?}",
                h
            );
        }
        assert_eq!(with("on", ["10-10", "20", "30", "40"]), Ok(()), "one value");
        let mut s = fresh(2);
        s.insert("RandomTrailers".into(), "on".into());
        assert!(check_set(&s).is_err(), "its headers are ranges");
        assert_eq!(check_set(&set(&[("RandomTrailers", "on")])), Ok(()));
    }

    /// 1 to 4 say «WireGuard» to everybody who looks, unless the header is hidden
    #[test]
    fn wireguards_own_headers_only_stand_when_they_are_hidden() {
        let s = fresh(3);
        // trailers never without the bound: every small packet would grow to half a full one, off the customer's volume
        assert_eq!(s["RandomTrailers"], "on");
        assert!(range(&s["ContentPaddingAddition"], 0, 64).is_some_and(|(_, most)| most > 0));
        assert_eq!((s["H1"].as_str(), s["H4"].as_str()), ("1", "4"));
        let mut bare = s.clone();
        bare.remove("HeaderProtectionKey");
        assert!(check_set(&bare).unwrap_err().starts_with("H1 to H4"));
        for (k, v) in [("H1", "9"), ("H4", "4-9")] {
            let mut mixed = s.clone();
            mixed.insert(k.into(), v.into());
            assert!(check_set(&mixed).is_err(), "{} {}", k, v);
        }
    }

    const CONF: &str = "[Interface]\nAddress = 10.67.0.1/16\nPrivateKey = k\nJc = 4 # junk\nJmin = 40\nS1 = 20\nH1 = 9\nPostUp = iptables -A x\n\n[Peer]\nPublicKey = p\n";

    #[test]
    fn the_servers_config_gets_exactly_the_new_values() {
        let s = set(&[("Jc", "7"), ("S1", "30"), ("S4", "12"), ("I1", "<t>")]);
        let new = with_params(CONF, &s).unwrap();
        assert_eq!(
            new,
            "[Interface]\nJc = 7\nS1 = 30\nS4 = 12\nI1 = <t>\nAddress = 10.67.0.1/16\nPrivateKey = k\nPostUp = iptables -A x\n\n[Peer]\nPublicKey = p\n"
        );
        assert_eq!(with_params(&new, &s).unwrap(), new);
        assert!(with_params("PrivateKey = k\n", &s).is_none());
        // what the interface shows is compared value by value
        assert!(has(&new, &s));
        assert!(!has(&new.replace("S4 = 12", "S4 = 0"), &s));
        let mut more = s.clone();
        more.insert("H1".into(), "9".into());
        assert!(!has(&new, &more));
        more.remove("H1");
        more.insert("S2".into(), "0".into());
        assert!(has(&new, &more), "0 is not set");
        // an interface nobody gave headers shows WireGuard's own, or none
        let third = fresh(3);
        let shown = lines(&third).join("\n");
        assert!(has(&shown, &third));
        let short: Vec<&str> = shown
            .lines()
            .filter(|l| !l.starts_with('H') || l.contains("Key"))
            .collect();
        assert!(has(&short.join("\n"), &third));
        assert!(!has(&shown.replace("H1 = 1", "H1 = 77"), &third));
        // a value that is left over from before is seen
        assert!(!has(&format!("{}\n[Interface]\nS3 = 5\n", new), &s));
    }
}
