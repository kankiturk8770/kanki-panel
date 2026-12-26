//! Hysteria2's settings (its page › Settings) in a server's config file, and the ports users may hop over.
use crate::corecfg::port_range;
use serde::{Deserialize, Serialize};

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
    /// congestion control ("" = BBR, "reno") and BBR's manner ("" = standard, "conservative", "aggressive")
    pub cc: String,
    pub bbr: String,
    /// 4.3: the disguise of the packets: "" = Salamander, "gecko", "none" = plain HTTP/3
    pub obfs: String,
    /// 4.3: the site a stranger sees who opens this server with a browser (without a disguise)
    pub masquerade: String,
    /// 4.3: the names of the sites are read from the users' traffic
    pub sniff: bool,
    /// 4.3: UDP ports that lead to Hysteria as well, "20000-30000"
    pub hop: String,
}

const HEAD: &str = "# kanki settings (written by the panel, changed there)\n";
const TAIL: &str = "# end of kanki settings\n";
/// Where the disguise was that the panel took out (a config that never had one is the admin's own)
const BARE: &str = "# kanki: packets without a disguise (obfs)\n";

/// The top-level keys of a config
fn top_keys(conf: &str) -> Vec<&str> {
    conf.lines()
        .filter(|l| !l.starts_with([' ', '#', '-', '\t']))
        .filter_map(|l| l.split_once(':').map(|x| x.0.trim()))
        .collect()
}

/// `conf` with `new` in the place of the block `key`
fn with_block(conf: &str, key: &str, new: &str) -> String {
    let (mut out, mut inside) = (String::new(), false);
    for l in conf.split_inclusive('\n') {
        if !l.starts_with([' ', '\t', '-']) && !l.trim().is_empty() {
            inside = l.split_once(':').is_some_and(|x| x.0.trim() == key);
            if inside {
                out.push_str(new);
            }
        }
        if !inside {
            out.push_str(l);
        }
    }
    out
}

/// The disguise a config has: ("salamander" | "gecko" | "" = none, its password)
pub fn obfs_of(conf: &str) -> (String, String) {
    let mut inside = false;
    let (mut kind, mut pass) = (String::new(), String::new());
    for l in conf.lines() {
        if !l.starts_with([' ', '\t']) {
            inside = l.starts_with("obfs:");
            continue;
        }
        let v = |k: &str| {
            let v = l.trim().strip_prefix(k)?.trim();
            Some(v.trim_matches(['"', '\'']).to_string())
        };
        if inside {
            if let Some(x) = v("type:") {
                kind = x;
            } else if let Some(x) = v("password:") {
                pass = x;
            }
        }
    }
    (kind, pass)
}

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
        // (what the panel sends is checked there; anything else is left out here as well)
        let reno = self.cc == "reno";
        let manner = ["conservative", "aggressive"].contains(&self.bbr.as_str());
        if reno {
            v.push(("congestion", "congestion:\n  type: reno\n".into()));
        } else if manner {
            v.push((
                "congestion",
                format!("congestion:\n  type: bbr\n  bbrProfile: {}\n", self.bbr),
            ));
        }
        if self.sniff {
            v.push(("sniff", "sniff:\n  enable: true\n".into()));
        }
        if let Some(Ok(site)) = crate::corecfg::check("hy2_masq", &self.masquerade) {
            if !site.is_empty() {
                v.push((
                    "masquerade",
                    format!("masquerade:\n  type: proxy\n  proxy:\n    url: {}\n    rewriteHost: true\n", site),
                ));
            }
        }
        v.into_iter()
            .filter(|(k, _)| !own.contains(k))
            .map(|(_, l)| l)
            .collect()
    }

    /// `conf` with these settings in it (None = they already are). `pass` = the password of this server's disguise.
    pub fn put_in(&self, conf: &str, pass: &str) -> Option<String> {
        let rest = match (conf.find(HEAD), conf.find(TAIL)) {
            (Some(a), Some(b)) if a < b => format!("{}{}", &conf[..a], &conf[b + TAIL.len()..]),
            _ => conf.to_string(),
        };
        let kind = match self.obfs.as_str() {
            "none" => "",
            "gecko" => "gecko",
            _ => "salamander",
        };
        // a disguise with another password, or a config that never had one, is the admin's own
        let block = if kind.is_empty() {
            BARE.to_string()
        } else {
            format!(
                "obfs:\n  type: {k}\n  {k}:\n    password: {}\n",
                pass,
                k = kind
            )
        };
        let rest = match obfs_of(&rest) {
            _ if pass.is_empty() => rest,
            (is, has) if !is.is_empty() && is != kind && has == pass => {
                with_block(&rest, "obfs", &block)
            }
            (is, _) if is.is_empty() && !kind.is_empty() => rest.replacen(BARE, &block, 1),
            _ => rest,
        };
        let lines = self.lines(&top_keys(&rest));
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

// ------------------------------------------------------------------ hopping over ports

const CHAIN: &str = "KANKI-HOP";

/// The port Hysteria listens on («listen: :8443»)
pub fn listen_port(conf: &str) -> Option<u16> {
    conf.lines()
        .find_map(|l| l.strip_prefix("listen:"))?
        .trim()
        .trim_matches(['"', '\''])
        .rsplit(':')
        .next()?
        .parse()
        .ok()
}

/// The parts of `hop` that `busy` covers, in order, those that touch as one
fn taken(hop: (u16, u16), busy: &[(u16, u16)]) -> Vec<(u16, u16)> {
    let mut v: Vec<(u16, u16)> = busy
        .iter()
        .map(|b| (b.0.max(hop.0), b.1.min(hop.1)))
        .filter(|b| b.0 <= b.1)
        .collect();
    v.sort_unstable();
    let mut out: Vec<(u16, u16)> = vec![];
    for b in v {
        match out.last_mut() {
            Some(l) if b.0 <= l.1.saturating_add(1) => l.1 = l.1.max(b.1),
            _ => out.push(b),
        }
    }
    out
}

/// The chain as `iptables -t nat -S` prints it: a new flow to one of the ports goes to Hysteria's. The ports something else
/// on this server answers on (`busy`, first and last) keep their own flows.
fn chain(hop: (u16, u16), to: u16, busy: &[(u16, u16)]) -> Vec<String> {
    let mut v = vec![format!("-N {}", CHAIN)];
    v.extend(taken(hop, busy).iter().map(|(a, b)| {
        let ports = if a == b {
            a.to_string()
        } else {
            format!("{}:{}", a, b)
        };
        format!("-A {} -p udp -m udp --dport {} -j RETURN", CHAIN, ports)
    }));
    v.push(format!(
        "-A {} -p udp -m udp --dport {}:{} -j REDIRECT --to-ports {}",
        CHAIN, hop.0, hop.1, to
    ));
    v
}

/// Makes the firewall lead the ports `hop` to Hysteria's (None = none, what was there goes). Cheap when nothing changed.
/// Blocking.
pub fn hop(hop: Option<(u16, u16)>, conf: &str) -> Result<(), String> {
    let want = match (hop, listen_port(conf)) {
        (Some(h), Some(to)) => {
            let mut busy = crate::fw::udp_in_use(CHAIN);
            busy.retain(|b| *b != (to, to));
            chain(h, to, &busy)
        }
        _ => vec![],
    };
    let mut errs = vec![];
    for t in ["iptables", "ip6tables"] {
        if !crate::isolate::tool_here(t) {
            continue;
        }
        if let Err(e) = put_chain(t, &want) {
            errs.push(e);
        }
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(format!("the ports to hop over: {}", errs.join("; ")))
    }
}

/// The `iptables-restore` input that puts the jump to the chain behind every other rule of PREROUTING, once (None = there it
/// is). Whoever leads single ports elsewhere (kanki-tunnel's forwards, Docker) is asked first; the range gets the rest.
fn jump_last(prerouting: &str) -> Option<String> {
    let rules: Vec<&str> = prerouting
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("-A "))
        .collect();
    let ours = format!("-A PREROUTING -p udp -j {}", CHAIN);
    let n = rules.iter().filter(|l| **l == ours).count();
    if n == 1 && rules.last() == Some(&ours.as_str()) {
        return None;
    }
    let old = ours.replacen("-A", "-D", 1) + "\n";
    Some(format!("*nat\n{}{}\nCOMMIT\n", old.repeat(n), ours))
}

fn put_chain(t: &str, want: &[String]) -> Result<(), String> {
    let run = |args: &[&str]| crate::sys::run(t, args, 15);
    let said = |what: &str, out: &str| format!("{} {}: {}", t, what, crate::sys::last_line(out));
    let jump = ["PREROUTING", "-p", "udp", "-j", CHAIN];
    let with = |op: &'static str| [&["-w", "-t", "nat", op][..], &jump[..]].concat();
    let (there, now) = run(&["-w", "-t", "nat", "-S", CHAIN]);
    if want.is_empty() {
        if there {
            // the jump first: a chain that is in use cannot go
            while run(&with("-D")).0 {}
            for op in ["-F", "-X"] {
                let (ok, out) = run(&["-w", "-t", "nat", op, CHAIN]);
                if !ok {
                    return Err(said(op, &out));
                }
            }
        }
        return Ok(());
    }
    let restore = |text: &str| {
        crate::wg::tool_run(&format!("{}-restore", t), &["-w", "--noflush"], Some(text)).map(drop)
    };
    if !there
        || now
            .lines()
            .map(str::trim)
            .ne(want.iter().map(String::as_str))
    {
        // the whole chain at once: no flow finds it half full
        let rules: String = want.iter().skip(1).map(|r| format!("{}\n", r)).collect();
        let text = format!("*nat\n:{} - [0:0]\n{}COMMIT\n", CHAIN, rules);
        restore(&text)?;
    }
    let (ok, out) = run(&["-w", "-t", "nat", "-S", "PREROUTING"]);
    if !ok {
        return Err(said("PREROUTING", &out));
    }
    jump_last(&out).map_or(Ok(()), |text| restore(&text))
}

/// The range of `hop` as the settings have it
pub fn hop_range(c: &Hy2) -> Option<(u16, u16)> {
    port_range(&c.hop)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONF: &str = "listen: :8443\nobfs:\n  type: salamander\n  salamander:\n    password: pw\nauth:\n  type: http\n";

    #[test]
    fn hysterias_settings_go_in_change_and_come_out() {
        let none = Hy2::default();
        assert!(
            none.put_in(CONF, "pw").is_none(),
            "the default writes nothing"
        );
        let a = Hy2 {
            idle: 60,
            up: 20,
            down: 100,
            ignore_bw: true,
            bbr: "aggressive".into(),
            sniff: true,
            ..Default::default()
        };
        let one = a.put_in(CONF, "pw").unwrap();
        assert!(one.starts_with(CONF));
        for x in [
            "quic:\n  maxIdleTimeout: 60s\n",
            "bandwidth:\n  up: 100 mbps\n  down: 20 mbps\n",
            "ignoreClientBandwidth: true\n",
            "congestion:\n  type: bbr\n  bbrProfile: aggressive\n",
            "sniff:\n  enable: true\n",
        ] {
            assert!(one.contains(x), "{}", x);
        }
        assert!(!one.contains("disableUDP"));
        assert!(
            a.put_in(&one, "pw").is_none(),
            "nothing changed: no restart"
        );
        let b = Hy2 {
            no_udp: true,
            cc: "reno".into(),
            bbr: "aggressive".into(),
            ..Default::default()
        };
        let two = b.put_in(&one, "pw").unwrap();
        assert!(two.contains("disableUDP: true") && !two.contains("quic:"));
        assert!(two.contains("congestion:\n  type: reno\n") && !two.contains("bbrProfile"));
        assert_eq!(two.matches(HEAD).count(), 1);
        assert_eq!(none.put_in(&two, "pw").as_deref(), Some(CONF));
        // a value the panel would never send does not become a line of the config
        let bad = Hy2 {
            bbr: "x\nacl:\n".into(),
            masquerade: "https://a.b/\nacl: 1".into(),
            ..Default::default()
        };
        assert!(bad.put_in(CONF, "pw").is_none());
    }

    #[test]
    fn the_disguise_changes_and_comes_back() {
        let g = Hy2 {
            obfs: "gecko".into(),
            ..Default::default()
        };
        let one = g.put_in(CONF, "pw").unwrap();
        assert_eq!(obfs_of(&one), ("gecko".to_string(), "pw".to_string()));
        assert_eq!(one.matches("password: pw").count(), 1);
        assert!(g.put_in(&one, "pw").is_none());
        let n = Hy2 {
            obfs: "none".into(),
            masquerade: "https://www.example.com/".into(),
            ..Default::default()
        };
        let two = n.put_in(&one, "pw").unwrap();
        assert_eq!(obfs_of(&two).0, "");
        assert!(two
            .contains("masquerade:\n  type: proxy\n  proxy:\n    url: https://www.example.com/\n"));
        assert!(n.put_in(&two, "pw").is_none());
        assert_eq!(Hy2::default().put_in(&two, "pw").as_deref(), Some(CONF));
        assert_eq!(top_keys(CONF), ["listen", "obfs", "auth"]);
        // one that never had a disguise stays so
        let plain = "listen: :443\nauth:\n  type: http\n";
        assert!(Hy2::default().put_in(plain, "pw").is_none() && g.put_in(plain, "pw").is_none());
        // one with another password is the admin's own, and without the password nothing is guessed
        assert!(g.put_in(CONF, "other").is_none());
        assert!(g.put_in(CONF, "").is_none());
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
        let t = h.put_in(&own, "pw").unwrap();
        assert_eq!(t.matches("udpIdleTimeout").count(), 1);
        assert_eq!(t.matches("quic:").count(), 1);
        assert!(t.contains("disableUDP: true"));
    }

    #[test]
    fn the_ports_lead_to_hysteria_except_the_ones_in_use() {
        assert_eq!(listen_port(CONF), Some(8443));
        assert_eq!(listen_port("listen: \"[::]:443\"\n"), Some(443));
        assert_eq!(listen_port("listen: x\n"), None);
        assert_eq!(
            chain(
                (20000, 30000),
                8443,
                &[
                    (53, 53),
                    (21820, 21820),
                    (51820, 51820),
                    // a tunnel's forwards: a range that begins below, two that touch, one that ends above
                    (19990, 20010),
                    (25000, 25010),
                    (25011, 25020),
                    (25005, 25005),
                    (29999, 40000),
                ]
            ),
            [
                "-N KANKI-HOP",
                "-A KANKI-HOP -p udp -m udp --dport 20000:20010 -j RETURN",
                "-A KANKI-HOP -p udp -m udp --dport 21820 -j RETURN",
                "-A KANKI-HOP -p udp -m udp --dport 25000:25020 -j RETURN",
                "-A KANKI-HOP -p udp -m udp --dport 29999:30000 -j RETURN",
                "-A KANKI-HOP -p udp -m udp --dport 20000:30000 -j REDIRECT --to-ports 8443"
            ]
        );
    }

    #[test]
    fn whoever_forwards_a_port_is_asked_before_the_hopping() {
        let (hop, fwd) = (
            "-A PREROUTING -p udp -j KANKI-HOP\n",
            "-A PREROUTING -j KFWD-PRE\n",
        );
        let head = "-P PREROUTING ACCEPT\n";
        let last = |r: &[&str]| jump_last(&format!("{}{}", head, r.concat()));
        assert_eq!(last(&[fwd, hop]), None);
        assert_eq!(
            last(&[fwd]).as_deref(),
            Some("*nat\n-A PREROUTING -p udp -j KANKI-HOP\nCOMMIT\n")
        );
        // from before: it was put in front, and a second copy came with a restored firewall
        assert_eq!(
            last(&[hop, fwd, hop, "-A PREROUTING -p udp --dport 4000 -j DNAT --to-destination 10.88.1.1:1\n"])
                .as_deref(),
            Some("*nat\n-D PREROUTING -p udp -j KANKI-HOP\n-D PREROUTING -p udp -j KANKI-HOP\n-A PREROUTING -p udp -j KANKI-HOP\nCOMMIT\n")
        );
    }

    /// The real tools: the tunnels' forwards (a chain of kanki-tunnel's and a rule of an AmneziaWG link) keep their ports, a
    /// round that finds everything right writes nothing. Needs root and iptables (`scripts/kernel_tests.sh`).
    #[test]
    #[ignore]
    fn the_kernel_keeps_the_tunnels_ports_out_of_the_hopping() {
        let ipt = |a: &str| {
            let a: Vec<&str> = ["-w", "-t", "nat"]
                .into_iter()
                .chain(a.split(' '))
                .collect();
            let (ok, out) = crate::sys::run("iptables", &a, 15);
            assert!(ok, "{:?}: {}", a, out);
            out
        };
        // what 4.5.2 left: the jump in front of everything
        ipt("-N KANKI-HOP");
        ipt("-I PREROUTING -p udp -j KANKI-HOP");
        ipt("-N KFWD-PRE");
        ipt("-A PREROUTING -j KFWD-PRE");
        ipt("-A KFWD-PRE -p udp --dport 21000 -j DNAT --to-destination 10.89.0.2:51820");
        ipt("-A PREROUTING -p udp -m addrtype --dst-type LOCAL --dport 22000 -j DNAT --to-destination 10.88.1.1:443");
        let on = || hop(Some((20000, 30000)), "listen: :8443\n").expect("hop");
        on();
        // (this machine's own services may be in the list too)
        let list = ipt("-S KANKI-HOP");
        let rules: Vec<&str> = list.lines().collect();
        for port in ["21000", "22000"] {
            let own = format!("-A KANKI-HOP -p udp -m udp --dport {} -j RETURN", port);
            assert!(rules.contains(&own.as_str()), "{}", list);
        }
        let all = "-A KANKI-HOP -p udp -m udp --dport 20000:30000 -j REDIRECT --to-ports 8443";
        assert_eq!(rules.last(), Some(&all), "{}", list);
        let pre = ipt("-S PREROUTING");
        assert_eq!(pre.matches("KANKI-HOP").count(), 1, "{}", pre);
        assert!(pre.trim_end().ends_with("-j KANKI-HOP"), "{}", pre);
        // counters survive a round that has nothing to do
        ipt(&format!(
            "{} -c 7 420",
            all.replace("-A KANKI-HOP", &format!("-R KANKI-HOP {}", rules.len() - 1))
        ));
        on();
        let now = ipt("-v -S KANKI-HOP");
        assert!(now.contains("-c 7 420"), "rebuilt: {}", now);
        // the tunnel is gone: its port hops again; hopping off: nothing of it stays, the tunnels' rules do
        ipt("-F KFWD-PRE");
        on();
        assert!(!ipt("-S KANKI-HOP").contains("21000"));
        hop(None, "listen: :8443\n").expect("off");
        let all = ipt("-S");
        assert!(
            !all.contains("KANKI-HOP") && all.contains("--dport 22000"),
            "{}",
            all
        );
    }
}
