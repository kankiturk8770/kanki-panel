//! AmneziaWG's own parameters, all of them (generations 1, 2 and 3.1): what each may be, which ones a server and its
//! users must share, a new set for a server, and putting one into a running server.
//!
//! Shared ones live in the server's `awg0.conf` and reach every config made for it; changing one makes every config made
//! before useless, so nothing here changes them by itself. The user's own ones (junk, signature packets, timings) are the
//! panel's settings: a config with other values talks to the same server.
use rand::Rng;
use std::collections::BTreeMap;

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

/// Header values a message may start with (1 to 4 are WireGuard's own)
const HEADER: Kind = Kind::Range(5, 2_147_483_647);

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

/// The biggest signature packet: what fits any network in one piece
const MAX_PACKET: usize = 1200;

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
            Some(("r" | "rd" | "rc", len)) => number(len.trim(), 1, MAX_PACKET as u32)? as usize,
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
                "tags like <b 0x01ff><r 16><rd 4><rc 4><t>, together at most {} bytes",
                MAX_PACKET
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
        .filter_map(|k| Some((k, range(s.get(k)?, 5, u32::MAX)?)))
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

/// A new set of the shared values (and the server's junk) for a server whose apps know generation `gen`
pub fn fresh(gen: u8) -> Set {
    let mut r = rand::thread_rng();
    let mut s = Set::new();
    let mut put = |k: &str, v: String| {
        s.insert(k.to_string(), v);
    };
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
        put("S4", r.gen_range(12..=20).to_string());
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
    if gen >= 3 {
        put("HeaderProtectionKey", crate::wg::genpsk());
    }
    s
}

/// Ready-made first packets a phone may send before its handshake: (name, tags). They look like the opening of
/// something every network lets through.
pub fn signature(name: &str, domain: &str) -> Option<String> {
    Some(match name {
        // a QUIC v1 Initial of 1200 bytes, as every browser opens a site with
        "quic" => "<b 0xc30000000108><r 8><b 0x0000449e><r 1182>".to_string(),
        // a STUN binding request, as every call begins
        "stun" => "<b 0x000100002112a442><r 12>".to_string(),
        // a DNS question for a name
        "dns" => {
            let labels: Vec<&str> = domain.trim().trim_end_matches('.').split('.').collect();
            let ok = |l: &&str| {
                (1..=63).contains(&l.len())
                    && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            };
            if labels.len() < 2 || domain.len() > 200 || !labels.iter().all(ok) {
                return None;
            }
            let mut name = vec![];
            for l in labels {
                name.push(l.len() as u8);
                name.extend(l.to_ascii_lowercase().bytes());
            }
            format!(
                "<r 2><b 0x01000001000000000000{}0000010001>",
                hex::encode(name)
            )
        }
        _ => return None,
    })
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
    let empty = |v: &&String| matches!(v.as_str(), "" | "0" | "off");
    PARAMS
        .iter()
        .all(|d| s.get(d.key).filter(|v| !empty(v)) == is.get(d.key).filter(|v| !empty(v)))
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

/// The newest generation this server's AmneziaWG takes (0 = there is none). Asked once per start of the program and
/// after a change: it makes an interface for a moment.
pub fn level() -> u8 {
    static LEVEL: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    if !std::path::Path::new(CONF).exists() {
        return 0;
    }
    *LEVEL.get_or_init(|| {
        (1..=3)
            .rev()
            .find(|gen| try_out(&fresh(*gen)).is_ok())
            .unwrap_or(0)
    })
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
            ("H1", "4"),
            ("H1", "20-10"),
            ("H1", "1-2-3"),
            ("S1", "1133"),
            ("I1", ""),
            ("I1", "<b 0xabc>"),
            ("I1", "<b abcd>"),
            ("I1", "<r 0>"),
            ("I1", "<r 1000><r 1000>"),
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
        let mut s = fresh(3);
        s.insert("RandomTrailers".into(), "on".into());
        assert!(check_set(&s).is_err(), "its headers are ranges");
        assert_eq!(check_set(&set(&[("RandomTrailers", "on")])), Ok(()));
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
        // a value that is left over from before is seen
        assert!(!has(&format!("{}\n[Interface]\nS3 = 5\n", new), &s));
    }

    #[test]
    fn the_ready_made_packets_are_real_ones() {
        assert_eq!(packet_len(&signature("quic", "").unwrap()), Some(1200));
        assert_eq!(packet_len(&signature("stun", "").unwrap()), Some(20));
        let d = signature("dns", "www.example.com").unwrap();
        assert_eq!(
            d,
            "<r 2><b 0x0100000100000000000003777777076578616d706c6503636f6d0000010001>"
        );
        // 12 bytes of header, the name (17), type and class
        assert_eq!(packet_len(&d), Some(33));
        for bad in ["", "localhost", "a..b", "a b.c", "x.y>\nPostUp=1"] {
            assert_eq!(signature("dns", bad), None, "{:?}", bad);
        }
        assert_eq!(signature("tls", ""), None);
    }
}
