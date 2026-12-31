//! 4.0: the settings of each core of its own (their pages › Settings), kept with the panel's settings and checked there:
//! WireGuard and AmneziaWG in every config a user downloads (AmneziaWG: the user's side alone, so older configs keep
//! working; what the server and its users must share is the server's own, see `awgconf`), and Hysteria2's, which go to
//! every server with its sync (`hy2conf`). Xray's are in `crate::xray::panel`.
use crate::awgconf;
use crate::hy2conf::Hy2;
use crate::App;

/// What a setting may be (empty = the default, always)
#[derive(Clone, Copy)]
enum Kind {
    Num(i64, i64),
    Switch,
    OneOf(&'static [&'static str]),
    /// a parameter of AmneziaWG
    Awg(&'static str),
    /// a host name
    Name,
    /// a site: `https://…`
    Site,
    /// UDP ports, `from-to`
    Ports,
}

/// The settings, in the order of the pages
const FIELDS: &[(&str, Kind)] = &[
    ("wg_keepalive", Kind::Num(0, 300)),
    ("awg_keepalive", Kind::Num(0, 300)),
    ("awg_jc", Kind::Awg("Jc")),
    ("awg_jmin", Kind::Awg("Jmin")),
    ("awg_jmax", Kind::Awg("Jmax")),
    // what a phone sends before its handshake: ready-made packets (`awgsign`), the admin's own, or nothing; empty = the
    // ready-made ones on a server whose apps know them anyway
    (
        "awg_sign",
        Kind::OneOf(&["dns", "quic", "stun", "own", "none"]),
    ),
    ("awg_sign_name", Kind::Name),
    ("awg_i1", Kind::Awg("I1")),
    ("awg_i2", Kind::Awg("I2")),
    ("awg_i3", Kind::Awg("I3")),
    ("awg_i4", Kind::Awg("I4")),
    ("awg_i5", Kind::Awg("I5")),
    ("awg_padding", Kind::Awg("ContentPaddingAddition")),
    ("awg_rekey_after", Kind::Awg("RekeyAfterTime")),
    ("awg_rekey_timeout", Kind::Awg("RekeyTimeout")),
    ("awg_reject_after", Kind::Awg("RejectAfterTime")),
    ("awg_idle_timeout", Kind::Awg("KeepaliveTimeout")),
    ("awg_attempts", Kind::Awg("MaxHandshakeAttempts")),
    // Hysteria's own limits: quic.maxIdleTimeout 4s to 120s, udpIdleTimeout 2s to 600s
    ("hy2_idle", Kind::Num(4, 120)),
    ("hy2_udp_idle", Kind::Num(2, 600)),
    ("hy2_up", Kind::Num(0, 100_000)),
    ("hy2_down", Kind::Num(0, 100_000)),
    ("hy2_ignore_bw", Kind::Switch),
    ("hy2_udp", Kind::Switch),
    ("hy2_cc", Kind::OneOf(&["reno"])),
    ("hy2_bbr", Kind::OneOf(&["conservative", "aggressive"])),
    ("hy2_obfs_type", Kind::OneOf(&["gecko", "none"])),
    ("hy2_masq", Kind::Site),
    ("hy2_sniff", Kind::Switch),
    ("hy2_hop", Kind::Ports),
];

/// The names of all of them (they are saved like the panel's own settings)
pub fn keys() -> impl Iterator<Item = &'static str> {
    FIELDS.iter().map(|f| f.0)
}

/// Seconds between the keepalive packets of a config when the setting is empty (NAT boxes forget a UDP flow after 30)
const KEEPALIVE: u16 = 25;
/// The fewest and the most ports users may hop over
const HOP: std::ops::RangeInclusive<u16> = 10..=20_000;

/// «20000-30000»: from 1024 up, and below the ports the server opens its own connections from (Linux: 32768 up)
pub fn port_range(t: &str) -> Option<(u16, u16)> {
    let (a, b) = t.split_once('-')?;
    let (a, b): (u16, u16) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    (a >= 1024 && a <= b && b < 32_768 && HOP.contains(&(b - a + 1))).then_some((a, b))
}

fn host_name(t: &str) -> bool {
    t.len() <= 200
        && t.split('.').count() >= 2
        && t.split('.').all(|l| {
            (1..=63).contains(&l.len()) && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

/// The value a setting of a core is saved as (empty = the default), or why it is refused. None = not one of them
pub fn check(k: &str, t: &str) -> Option<Result<String, String>> {
    let (_, kind) = FIELDS.iter().find(|f| f.0 == k)?;
    if t.is_empty() {
        return Some(Ok(String::new()));
    }
    let same = |ok: bool, want: String| if ok { Ok(t.to_string()) } else { Err(want) };
    Some(match kind {
        Kind::Num(lo, hi) => match t.parse::<i64>() {
            Ok(n) if (*lo..=*hi).contains(&n) => Ok(n.to_string()),
            _ => Err(format!("{} to {}", lo, hi)),
        },
        Kind::Switch => same(matches!(t, "0" | "1"), "on or off".into()),
        Kind::OneOf(v) => same(v.contains(&t), v.join(", ")),
        Kind::Awg(p) => awgconf::check(p, t).map(|()| t.to_string()),
        Kind::Name => same(host_name(t), "a name like www.example.com".into()),
        Kind::Site => {
            let host = t.strip_prefix("https://").map(|h| h.trim_end_matches('/'));
            match host.filter(|h| host_name(h)) {
                Some(h) => Ok(format!("https://{}/", h)),
                None => Err("a site like https://www.example.com/".into()),
            }
        }
        Kind::Ports => match port_range(t) {
            Some((a, b)) => Ok(format!("{}-{}", a, b)),
            None => Err(format!(
                "from-to, like 20000-30000 ({} to {} ports, below 32768)",
                HOP.start(),
                HOP.end()
            )),
        },
    })
}

fn number<T: std::str::FromStr>(app: &App, k: &str) -> Option<T> {
    app.db.get(k).trim().parse().ok()
}

/// PersistentKeepalive of a `wg` or `awg` config (0 = none is sent)
pub fn keepalive(app: &App, core: &str) -> u16 {
    number(app, &format!("{}_keepalive", core)).unwrap_or(KEEPALIVE)
}

/// AmneziaWG's parameters of a user's config, in their order: what the server's config says (every value both sides must
/// share is in it), with the user's own side as set in the panel. In compatibility mode only what every AmneziaWG app
/// knows, and what the server cannot do without. `seed` = whose config it is (`awgsign::packets`).
pub fn awg_params(app: &App, server: &[(String, String)], seed: &str) -> Vec<(String, String)> {
    let set = |k: &str| Some(app.db.get(k).trim().to_string()).filter(|v| !v.is_empty());
    let mut s: awgconf::Set = server
        .iter()
        // (a value the panel would not write itself reaches no config)
        .filter(|(k, v)| awgconf::check(k, v).is_ok())
        .cloned()
        .collect();
    // it is the server's word on its own answers
    s.remove("DisableCookies");
    let own = FIELDS.iter().filter_map(|(k, kind)| match kind {
        Kind::Awg(p) => Some((*p, set(k)?)),
        _ => None,
    });
    // half a pair, or a pair the wrong way round, is refused by the client: then the server's own pair stays
    let pair = matches!(
        (number::<u32>(app, "awg_jmin"), number::<u32>(app, "awg_jmax")),
        (Some(a), Some(b)) if a < b
    );
    let sign = set("awg_sign").unwrap_or_default();
    for (p, v) in own {
        let skip = match p {
            "Jmin" | "Jmax" => !pair,
            // the admin's own packets count only when they are chosen
            "I1" | "I2" | "I3" | "I4" | "I5" => sign != "own",
            _ => false,
        };
        if !skip {
            s.insert(p.to_string(), v);
        }
    }
    // (an app of the first generation would refuse the whole config)
    let kind = match sign.as_str() {
        "" if awgconf::generation(&s) >= 2 => "quic",
        x => x,
    };
    let name = set("awg_sign_name").unwrap_or_else(|| "www.google.com".into());
    for (i, p) in (1..).zip(crate::awgsign::packets(kind, &name, seed).unwrap_or_default()) {
        s.insert(format!("I{}", i), p);
    }
    let compat = app.db.on("awg_compat");
    awgconf::PARAMS
        .iter()
        .filter(|d| !compat || d.gen == 1 || d.shared)
        .filter_map(|d| Some((d.key.to_string(), s.get(d.key)?.clone())))
        .collect()
}

pub fn hy2(app: &App) -> Hy2 {
    let s = |k: &str| app.db.get(k).trim().to_string();
    Hy2 {
        idle: number(app, "hy2_idle").unwrap_or(0),
        udp_idle: number(app, "hy2_udp_idle").unwrap_or(0),
        up: number(app, "hy2_up").unwrap_or(0),
        down: number(app, "hy2_down").unwrap_or(0),
        ignore_bw: s("hy2_ignore_bw") == "1",
        no_udp: s("hy2_udp") == "0",
        cc: s("hy2_cc"),
        bbr: s("hy2_bbr"),
        obfs: s("hy2_obfs_type"),
        masquerade: s("hy2_masq"),
        sniff: s("hy2_sniff") == "1",
        hop: s("hy2_hop"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_checked() {
        assert!(check("dns", "1").is_none());
        for (k, good, saved) in [
            ("hy2_idle", "", ""),
            ("hy2_idle", "060", "60"),
            ("hy2_udp", "0", "0"),
            ("awg_i1", "<b 0x01><r 4>", "<b 0x01><r 4>"),
            ("awg_sign", "dns", "dns"),
            ("awg_sign_name", "www.example.com", "www.example.com"),
            (
                "hy2_masq",
                "https://www.example.com",
                "https://www.example.com/",
            ),
            ("hy2_hop", "20000 - 30000", "20000-30000"),
            ("awg_rekey_after", "100-140", "100-140"),
        ] {
            assert_eq!(check(k, good).unwrap(), Ok(saved.to_string()), "{}", k);
        }
        for (k, bad) in [
            ("hy2_idle", "3"),
            ("hy2_udp", "yes"),
            ("awg_jc", "1; x"),
            ("wg_keepalive", "-1"),
            ("awg_jmax", "9000"),
            ("awg_i1", "<x>"),
            ("awg_sign", "tls"),
            ("awg_sign_name", "a b.c"),
            ("hy2_masq", "http://www.example.com/"),
            ("hy2_masq", "https://example.com/a?b"),
            ("hy2_hop", "20000"),
            ("hy2_hop", "30000-20000"),
            ("hy2_hop", "80-200"),
            ("hy2_hop", "1024-32000"),
            ("hy2_hop", "30000-40000"),
            ("hy2_cc", "cubic"),
        ] {
            assert!(check(k, bad).unwrap().is_err(), "{} {}", k, bad);
        }
    }

    fn server() -> Vec<(String, String)> {
        [
            ("Jc", "4"),
            ("Jmin", "40"),
            ("Jmax", "70"),
            ("S1", "15"),
            ("S2", "80"),
            ("S4", "12"),
            ("H1", "10-20"),
            ("DisableCookies", "on"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .into()
    }

    #[test]
    fn a_users_side_of_amneziawg_is_the_panels_and_the_shared_one_the_servers() {
        let app = crate::test_app();
        let get = |k: &str| {
            let v = awg_params(&app, &server(), "me");
            v.into_iter().find(|x| x.0 == k).map(|x| x.1)
        };
        assert_eq!(keepalive(&app, "wg"), KEEPALIVE);
        let site = |name: &str| crate::awgsign::packets("quic", name, "me").unwrap();
        // by itself: the opening of a site over HTTP/3, on every server but one of the first generation
        assert_eq!(get("Jc"), Some("4".into()));
        assert_eq!(get("I1"), Some(site("www.google.com")[0].clone()));
        assert_eq!(get("I2"), Some(site("www.google.com")[1].clone()));
        app.db.set("awg_sign_name", "www.example.com");
        assert_eq!(get("I1"), Some(site("www.example.com")[0].clone()));
        let first =
            [("S1", "15"), ("S2", "80"), ("H1", "9")].map(|(k, v)| (k.to_string(), v.to_string()));
        assert!(!awg_params(&app, &first, "me")
            .iter()
            .any(|x| x.0.starts_with('I')));
        app.db.set("awg_sign", "none");
        assert_eq!(get("I1"), None);
        assert_eq!(get("DisableCookies"), None, "the server's own affair");
        app.db.set("wg_keepalive", "0");
        app.db.set("awg_jc", "8");
        app.db.set("awg_jmin", "900");
        assert_eq!(
            (keepalive(&app, "wg"), keepalive(&app, "awg")),
            (0, KEEPALIVE)
        );
        // half a pair, and what must match the server, stay the server's
        assert_eq!(get("Jc"), Some("8".into()));
        assert_eq!(get("Jmin"), Some("40".into()));
        assert_eq!(get("S1"), Some("15".into()));
        app.db.set("awg_jmax", "1000");
        assert_eq!(get("Jmin"), Some("900".into()));
        // a ready-made first packet, or the admin's own ones (kept while another is chosen)
        app.db.set("awg_i1", "<t>");
        app.db.set("awg_i2", "<r 5>");
        app.db.set("awg_padding", "0-40");
        app.db.set("awg_sign", "stun");
        assert_eq!(
            get("I1"),
            crate::awgsign::packets("stun", "", "me").map(|p| p[0].clone())
        );
        assert_eq!(get("I2"), None);
        app.db.set("awg_sign", "own");
        assert_eq!(get("I1"), Some("<t>".into()));
        assert_eq!(get("I2"), Some("<r 5>".into()));
        assert_eq!(get("ContentPaddingAddition"), Some("0-40".into()));
        // old apps: nothing they do not know, but what the server needs
        app.db.set("awg_compat", "1");
        assert_eq!((get("I1"), get("ContentPaddingAddition")), (None, None));
        assert_eq!(
            (get("S4"), get("H1")),
            (Some("12".into()), Some("10-20".into()))
        );
        // a line break in a server's answer adds nothing to a config
        let bad = vec![("S1".to_string(), "15\nPostUp = x".to_string())];
        assert!(!awg_params(&app, &bad, "me").iter().any(|x| x.0 == "S1"));
    }

    #[test]
    fn hysterias_settings_are_read() {
        let app = crate::test_app();
        assert_eq!(hy2(&app), Hy2::default());
        app.db.set("hy2_udp", "0");
        app.db.set("hy2_hop", "20000-30000");
        assert_eq!(
            hy2(&app),
            Hy2 {
                no_udp: true,
                hop: "20000-30000".into(),
                ..Default::default()
            }
        );
    }
}
