//! 4.0: the settings of each core of its own (their pages › Settings), kept with the panel's settings and checked there:
//! WireGuard and AmneziaWG in every config a user downloads, AmneziaWG's junk packets (the user's side alone, so older
//! configs keep working), and Hysteria2's timeouts and limits, which go to every server with its sync.
//! Xray's are in `crate::xray::panel`.
use crate::App;
use serde::{Deserialize, Serialize};

/// The settings, in the order of the pages (all of them are in `api::SETTING_KEYS`)
pub const KEYS: &[&str] = &[
    "wg_keepalive",
    "awg_keepalive",
    "awg_jc",
    "awg_jmin",
    "awg_jmax",
    "hy2_idle",
    "hy2_udp_idle",
    "hy2_up",
    "hy2_down",
    "hy2_ignore_bw",
    "hy2_udp",
];

/// Seconds between the keepalive packets of a config when the setting is empty (NAT boxes forget a UDP flow after 30)
const KEEPALIVE: u16 = 25;
/// AmneziaWG's own limits of its junk packets
const MAX_JC: i64 = 128;
const MAX_JUNK: i64 = 1280;

/// The smallest and largest value of a number setting
fn range(k: &str) -> Option<(i64, i64)> {
    Some(match k {
        "wg_keepalive" | "awg_keepalive" => (0, 300),
        "awg_jc" => (0, MAX_JC),
        "awg_jmin" | "awg_jmax" => (0, MAX_JUNK),
        // Hysteria's own limits: quic.maxIdleTimeout 4s to 120s, udpIdleTimeout 2s to 600s
        "hy2_idle" => (4, 120),
        "hy2_udp_idle" => (2, 600),
        "hy2_up" | "hy2_down" => (0, 100_000),
        _ => return None,
    })
}

/// The value a setting of a core is saved as (empty = the default), or why it is refused. None = not one of them
pub fn check(k: &str, t: &str) -> Option<Result<String, String>> {
    if !KEYS.contains(&k) {
        return None;
    }
    let Some((lo, hi)) = range(k) else {
        return Some(match t {
            "" | "0" | "1" => Ok(t.to_string()),
            _ => Err("on or off".into()),
        });
    };
    Some(match t.parse::<i64>() {
        _ if t.is_empty() => Ok(String::new()),
        Ok(n) if (lo..=hi).contains(&n) => Ok(n.to_string()),
        _ => Err(format!("{} to {}", lo, hi)),
    })
}

fn number<T: std::str::FromStr>(app: &App, k: &str) -> Option<T> {
    app.db.get(k).trim().parse().ok()
}

/// PersistentKeepalive of a `wg` or `awg` config (0 = none is sent)
pub fn keepalive(app: &App, core: &str) -> u16 {
    number(app, &format!("{}_keepalive", core)).unwrap_or(KEEPALIVE)
}

/// The value of an AmneziaWG parameter in a user's config: the junk packets are the sender's own choice (the server
/// takes any), every other parameter must be the server's
pub fn awg_value(app: &App, k: &str, server: &str) -> String {
    let own = match k {
        "Jc" => "awg_jc",
        "Jmin" => "awg_jmin",
        "Jmax" => "awg_jmax",
        _ => return server.to_string(),
    };
    // a pair the wrong way round (Jmin above Jmax) is refused by the client: then the server's own pair stays
    let (lo, hi) = (
        number::<i64>(app, "awg_jmin"),
        number::<i64>(app, "awg_jmax"),
    );
    if k != "Jc" && !matches!((lo, hi), (Some(a), Some(b)) if a < b) {
        return server.to_string();
    }
    number::<i64>(app, own)
        .map(|n| n.to_string())
        .unwrap_or_else(|| server.to_string())
}

/// Hysteria2's settings as a server gets them. The default is Hysteria's own: then nothing is written there
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Hy2 {
    /// seconds without a packet after which a connection is closed (0 = Hysteria's 30)
    pub idle: u16,
    /// the same for one UDP flow of a user (0 = Hysteria's 60)
    pub udp_idle: u16,
    /// Mbit/s one user may send and get (0 = no limit)
    pub up: u32,
    pub down: u32,
    /// the speed a client asks for is not used: every one gets BBR
    pub ignore_bw: bool,
    /// UDP of the users is not relayed
    pub no_udp: bool,
}

pub fn hy2(app: &App) -> Hy2 {
    Hy2 {
        idle: number(app, "hy2_idle").unwrap_or(0),
        udp_idle: number(app, "hy2_udp_idle").unwrap_or(0),
        up: number(app, "hy2_up").unwrap_or(0),
        down: number(app, "hy2_down").unwrap_or(0),
        ignore_bw: app.db.get("hy2_ignore_bw") == "1",
        no_udp: app.db.get("hy2_udp") == "0",
    }
}

const HEAD: &str = "# kanki settings (written by the panel, changed there)\n";
const TAIL: &str = "# end of kanki settings\n";

impl Hy2 {
    /// The lines of Hysteria's config, without the keys the admin wrote in it by hand (`own`)
    fn lines(&self, own: &[&str]) -> String {
        let mut v: Vec<(&str, String)> = vec![];
        if self.idle > 0 {
            v.push((
                "quic",
                format!("quic:\n  maxIdleTimeout: {}s\n", self.idle.clamp(4, 120)),
            ));
        }
        if self.udp_idle > 0 {
            v.push((
                "udpIdleTimeout",
                format!("udpIdleTimeout: {}s\n", self.udp_idle.clamp(2, 600)),
            ));
        }
        if self.up > 0 || self.down > 0 {
            // the server's "up" is what the user downloads
            v.push((
                "bandwidth",
                format!(
                    "bandwidth:\n  up: {} mbps\n  down: {} mbps\n",
                    self.down, self.up
                ),
            ));
        }
        if self.ignore_bw {
            v.push((
                "ignoreClientBandwidth",
                "ignoreClientBandwidth: true\n".into(),
            ));
        }
        if self.no_udp {
            v.push(("disableUDP", "disableUDP: true\n".into()));
        }
        v.into_iter()
            .filter(|(k, _)| !own.contains(k))
            .map(|(_, l)| l)
            .collect()
    }

    /// `conf` with these settings in it (None = they already are)
    pub fn put_in(&self, conf: &str) -> Option<String> {
        let rest = match (conf.find(HEAD), conf.find(TAIL)) {
            (Some(a), Some(b)) if a < b => format!("{}{}", &conf[..a], &conf[b + TAIL.len()..]),
            _ => conf.to_string(),
        };
        let own: Vec<&str> = rest
            .lines()
            .filter(|l| !l.starts_with([' ', '#', '-', '\t']))
            .filter_map(|l| l.split_once(':').map(|x| x.0.trim()))
            .collect();
        let lines = self.lines(&own);
        let new = if lines.is_empty() {
            rest
        } else {
            let gap = if rest.is_empty() || rest.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            format!("{}{}{}{}{}", rest, gap, HEAD, lines, TAIL)
        };
        (new != conf).then_some(new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONF: &str = "listen: :8443\nobfs:\n  type: salamander\nauth:\n  type: http\n";

    #[test]
    fn hysterias_settings_go_in_change_and_come_out() {
        let none = Hy2::default();
        assert!(none.put_in(CONF).is_none(), "the default writes nothing");
        let a = Hy2 {
            idle: 60,
            up: 20,
            down: 100,
            ignore_bw: true,
            ..Default::default()
        };
        let one = a.put_in(CONF).unwrap();
        assert!(one.starts_with(CONF));
        assert!(one.contains("quic:\n  maxIdleTimeout: 60s\n"));
        assert!(one.contains("bandwidth:\n  up: 100 mbps\n  down: 20 mbps\n"));
        assert!(one.contains("ignoreClientBandwidth: true\n") && !one.contains("disableUDP"));
        assert!(a.put_in(&one).is_none(), "nothing changed: no restart");
        let b = Hy2 {
            no_udp: true,
            ..Default::default()
        };
        let two = b.put_in(&one).unwrap();
        assert!(two.contains("disableUDP: true") && !two.contains("quic:"));
        assert_eq!(two.matches(HEAD).count(), 1);
        assert_eq!(none.put_in(&two).as_deref(), Some(CONF));
    }

    /// A key twice makes the whole file unreadable for Hysteria: the admin's own line wins
    #[test]
    fn a_key_the_admin_wrote_is_left_alone() {
        let own = format!(
            "{}udpIdleTimeout: 90s\nquic:\n  initStreamReceiveWindow: 1\n",
            CONF
        );
        let h = Hy2 {
            idle: 60,
            udp_idle: 30,
            no_udp: true,
            ..Default::default()
        };
        let t = h.put_in(&own).unwrap();
        assert_eq!(t.matches("udpIdleTimeout").count(), 1);
        assert_eq!(t.matches("quic:").count(), 1);
        assert!(t.contains("disableUDP: true"));
    }

    #[test]
    fn values_are_checked_and_reach_the_configs() {
        for k in KEYS {
            assert!(
                crate::api::SETTING_KEYS.contains(k),
                "{} cannot be saved",
                k
            );
        }
        assert!(check("dns", "1").is_none());
        assert_eq!(check("hy2_idle", "").unwrap().unwrap(), "");
        assert_eq!(check("hy2_idle", "60").unwrap().unwrap(), "60");
        for (k, bad) in [
            ("hy2_idle", "3"),
            ("hy2_udp", "yes"),
            ("awg_jc", "1; x"),
            ("wg_keepalive", "-1"),
            ("awg_jmax", "9000"),
        ] {
            assert!(check(k, bad).unwrap().is_err(), "{} {}", k, bad);
        }
        let app = crate::test_app();
        assert_eq!(keepalive(&app, "wg"), KEEPALIVE);
        assert_eq!(awg_value(&app, "Jc", "4"), "4");
        app.db.set("wg_keepalive", "0");
        app.db.set("awg_jc", "8");
        app.db.set("awg_jmin", "900");
        assert_eq!(
            (keepalive(&app, "wg"), keepalive(&app, "awg")),
            (0, KEEPALIVE)
        );
        assert_eq!(awg_value(&app, "Jc", "4"), "8");
        // half a pair, and what must match the server, stay the server's
        assert_eq!(awg_value(&app, "Jmin", "40"), "40");
        assert_eq!(awg_value(&app, "S1", "15"), "15");
        app.db.set("awg_jmax", "1000");
        assert_eq!(awg_value(&app, "Jmax", "70"), "1000");
        app.db.set("hy2_udp", "0");
        assert_eq!(
            hy2(&app),
            Hy2 {
                no_udp: true,
                ..Default::default()
            }
        );
    }
}
