//! Two guards in the kernel's firewall around Xray: it opens no connection to this server's own loopback, and the ports of
//! inbounds that trust the CDN's header take connections only from the CDN.
use super::{last_line, run, xray_pid, API_PORT, QUICK};
use serde_json::Value;
use std::sync::Mutex;

const LO_CHAIN: &str = "KANKI-XRAY-LO";

/// One change of the guards at a time: a deploy and the status rounds beside it read the config and write the rules as
/// one step, so neither puts back what the other just replaced
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

/// Both guards for the config Xray runs now (None = Xray is gone from this server: both go). Blocking.
pub(super) fn set(config: Option<&Value>) -> Result<(), String> {
    let _one = one_at_a_time();
    let r = [
        loopback_guard(config),
        cdn_guard(config.unwrap_or(&Value::Null)),
    ];
    let errs: Vec<String> = r.into_iter().filter_map(Result::err).collect();
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs.join("; "))
    }
}

/// Puts back what the kernel lost of the guards: a reboot empties the firewall while systemd starts Xray with the config
/// it had, and no deploy runs for a config that is applied already. Only reads the rules when they are right, so every
/// status round may ask. `conf` is read under the lock: Null (no config, or one that does not read) says nothing about
/// what the rules should be, so they stay as they are. Blocking.
pub(super) fn heal(conf: impl Fn() -> Value) {
    let _one = one_at_a_time();
    let conf = conf();
    if conf.is_null() {
        return;
    }
    heal_loopback_guard(&conf);
    if let Err(e) = cdn_guard(&conf) {
        eprintln!("xray: {}", e);
    }
}

/// The loopback ports the config itself needs: fallback targets ("80", "127.0.0.1:2002"), outbounds to a
/// local proxy, and DNS (53)
fn loopback_ports(config: &Value) -> Vec<u16> {
    let local = |h: &str| {
        matches!(
            h.trim_matches(|c| c == '[' || c == ']'),
            "127.0.0.1" | "localhost" | "::1" | ""
        )
    };
    let mut v = vec![53u16];
    for ib in config["inbounds"].as_array().into_iter().flatten() {
        for f in ib["settings"]["fallbacks"].as_array().into_iter().flatten() {
            match &f["dest"] {
                Value::Number(n) => v.extend(n.as_u64().and_then(|p| u16::try_from(p).ok())),
                Value::String(d) => {
                    if let Some((h, p)) = d.rsplit_once(':') {
                        if local(h) {
                            v.extend(p.parse::<u16>().ok());
                        }
                    } else {
                        v.extend(d.parse::<u16>().ok());
                    }
                }
                _ => {}
            }
        }
    }
    for o in config["outbounds"].as_array().into_iter().flatten() {
        let s = &o["settings"];
        if s["address"].as_str().map(local).unwrap_or(false) {
            v.extend(s["port"].as_u64().and_then(|p| u16::try_from(p).ok()));
        }
    }
    // a local DNS server ("127.0.0.1:5353", "https://localhost:8053/dns-query", {address, port}) and a
    // freedom outbound that redirects to a local port
    let host_port = |a: &str| -> Option<u16> {
        let rest = a.split_once("://").map(|x| x.1).unwrap_or(a);
        let hp = rest.split('/').next().unwrap_or("");
        let (h, p) = hp.rsplit_once(':')?;
        if !local(h) {
            return None;
        }
        p.parse::<u16>().ok()
    };
    for d in config["dns"]["servers"].as_array().into_iter().flatten() {
        match d {
            Value::String(a) => v.extend(host_port(a)),
            Value::Object(_) => {
                let a = d["address"].as_str().unwrap_or("");
                if let Some(p) = d["port"].as_u64().and_then(|p| u16::try_from(p).ok()) {
                    if local(
                        a.split_once("://")
                            .map(|x| x.1)
                            .unwrap_or(a)
                            .split('/')
                            .next()
                            .unwrap_or(""),
                    ) {
                        v.push(p);
                    }
                }
                v.extend(host_port(a));
            }
            _ => {}
        }
    }
    for o in config["outbounds"].as_array().into_iter().flatten() {
        v.extend(o["settings"]["redirect"].as_str().and_then(host_port));
    }
    v.retain(|p| *p > 0 && *p != API_PORT);
    v.sort();
    v.dedup();
    v
}

/// What the loopback guard of one tool holds: (tool, destinations). 3.85: the unspecified addresses too
/// (a connection to 0.0.0.0 or :: reaches this server's own services).
const LO_DESTS: [(&str, &[&str]); 2] = [
    ("iptables", &["127.0.0.0/8", "0.0.0.0/8"]),
    ("ip6tables", &["::1/128", "::/128"]),
];

/// The rules of the guard chain: the ports the config needs, then REJECT
fn lo_chain_rules(ports: &[u16]) -> Vec<Vec<String>> {
    let mut v = vec![];
    for p in ports {
        for proto in ["tcp", "udp"] {
            v.push(vec![
                "-A".into(),
                LO_CHAIN.into(),
                "-p".into(),
                proto.into(),
                "--dport".into(),
                p.to_string(),
                "-j".into(),
                "RETURN".into(),
            ]);
        }
    }
    v.push(vec![
        "-A".into(),
        LO_CHAIN.into(),
        "-j".into(),
        "REJECT".into(),
    ]);
    v
}

/// The OUTPUT match that sends the Xray service's new loopback connections to the guard chain
fn lo_match(dest: &str) -> Vec<String> {
    [
        "-o",
        "lo",
        "-d",
        dest,
        "-m",
        "cgroup",
        "--path",
        "system.slice/kanki-xray.service",
        "-m",
        "conntrack",
        "--ctstate",
        "NEW",
        "-j",
        LO_CHAIN,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// `iptables -w <args>`
fn ipt(t: &str, args: &[String]) -> (bool, String) {
    let mut a: Vec<&str> = vec!["-w"];
    a.extend(args.iter().map(String::as_str));
    run(t, &a, QUICK)
}

fn with(head: &[&str], rest: &[String]) -> Vec<String> {
    head.iter()
        .map(|s| s.to_string())
        .chain(rest.iter().cloned())
        .collect()
}

/// Removes every OUTPUT jump to the guard chain, then the chain
fn lo_drop(t: &str) -> Result<(), String> {
    for (tool, dests) in LO_DESTS {
        if tool != t {
            continue;
        }
        for d in dests {
            let m = lo_match(d);
            while ipt(t, &with(&["-C", "OUTPUT"], &m)).0 {
                let (ok, out) = ipt(t, &with(&["-D", "OUTPUT"], &m));
                if !ok {
                    return Err(format!("{} -D OUTPUT: {}", t, last_line(&out)));
                }
            }
        }
    }
    if ipt(t, &with(&["-S", LO_CHAIN], &[])).0 {
        for a in [["-F", LO_CHAIN], ["-X", LO_CHAIN]] {
            let (ok, out) = ipt(t, &with(&a, &[]));
            if !ok {
                return Err(format!("{} {} {}: {}", t, a[0], LO_CHAIN, last_line(&out)));
            }
        }
    }
    Ok(())
}

/// Xray must not open connections to this server's own loopback (its control API has no password; the
/// panel and the other local services listen there) except to the ports its own config needs. A domain
/// that resolves to 127.0.0.1 gets past routing rules, so this is done by the kernel for the Xray service
/// only (its cgroup). Without iptables' cgroup match it stays with the routing rules. Blocking.
fn loopback_guard(config: Option<&Value>) -> Result<(), String> {
    static WARNED: std::sync::Once = std::sync::Once::new();
    let mut errs = vec![];
    for (t, dests) in LO_DESTS {
        if !run(t, &["-V"], QUICK).0 {
            continue;
        }
        let Some(cfg) = config else {
            if let Err(e) = lo_drop(t) {
                errs.push(e);
            }
            continue;
        };
        // the chain: made when missing, filled anew
        if !ipt(t, &with(&["-S", LO_CHAIN], &[])).0 {
            let (ok, out) = ipt(t, &with(&["-N", LO_CHAIN], &[]));
            if !ok {
                errs.push(format!("{} -N {}: {}", t, LO_CHAIN, last_line(&out)));
                continue;
            }
        }
        let (ok, out) = ipt(t, &with(&["-F", LO_CHAIN], &[]));
        if !ok {
            errs.push(format!("{} -F {}: {}", t, LO_CHAIN, last_line(&out)));
            continue;
        }
        if let Some(e) = lo_chain_rules(&loopback_ports(cfg)).iter().find_map(|r| {
            let (ok, out) = ipt(t, r);
            (!ok).then(|| format!("{} {}: {}", t, r.join(" "), last_line(&out)))
        }) {
            errs.push(e);
            continue;
        }
        // the kernel ties the rule to the service's cgroup of that moment, and a restart makes a new one:
        // the jump is always put in again
        for d in dests {
            let m = lo_match(d);
            while ipt(t, &with(&["-C", "OUTPUT"], &m)).0 {
                let (ok, out) = ipt(t, &with(&["-D", "OUTPUT"], &m));
                if !ok {
                    errs.push(format!("{} -D OUTPUT: {}", t, last_line(&out)));
                    break;
                }
            }
            let (ok, out) = ipt(t, &with(&["-I", "OUTPUT"], &m));
            if !ok {
                // no cgroup match here (or Xray is not running): nothing is blocked by the kernel, the
                // routing rules stay
                if let Err(e) = lo_drop(t) {
                    errs.push(e);
                }
                WARNED.call_once(|| eprintln!("xray: the kernel loopback guard is not available ({}); the routing rules still block 127.0.0.1", last_line(&out)));
                break;
            }
        }
    }
    *guard_pid().lock().unwrap_or_else(|e| e.into_inner()) = if config.is_some() {
        xray_pid()
    } else {
        String::new()
    };
    if errs.is_empty() {
        Ok(())
    } else {
        Err(format!("the loopback guard: {}", errs.join("; ")))
    }
}

/// the Xray process the loopback guard was last set for
fn guard_pid() -> &'static Mutex<String> {
    static P: std::sync::OnceLock<Mutex<String>> = std::sync::OnceLock::new();
    P.get_or_init(|| Mutex::new(String::new()))
}

/// Xray was started by systemd (a crash, a reboot) since the guard was set: set it again for the new process
fn heal_loopback_guard(conf: &Value) {
    let pid = xray_pid();
    if pid.is_empty() {
        return;
    }
    let last = guard_pid()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if pid != last {
        if let Err(e) = loopback_guard(Some(conf)) {
            eprintln!("xray: {}", e);
        }
    }
}

/// Cloudflare's addresses (https://www.cloudflare.com/ips/): the only ones that reach a CDN-only port
const CDN_V4: &[&str] = &[
    "173.245.48.0/20",
    "103.21.244.0/22",
    "103.22.200.0/22",
    "103.31.4.0/22",
    "141.101.64.0/18",
    "108.162.192.0/18",
    "190.93.240.0/20",
    "188.114.96.0/20",
    "197.234.240.0/22",
    "198.41.128.0/17",
    "162.158.0.0/15",
    "104.16.0.0/13",
    "104.24.0.0/14",
    "172.64.0.0/13",
    "131.0.72.0/22",
];

const CDN_V6: &[&str] = &[
    "2400:cb00::/32",
    "2606:4700::/32",
    "2803:f800::/32",
    "2405:b500::/32",
    "2405:8100::/32",
    "2a06:98c0::/29",
    "2c0f:f248::/32",
];

pub(crate) fn cdn_edge(ip: &str) -> bool {
    CDN_V4
        .iter()
        .chain(CDN_V6)
        .any(|c| crate::util::in_cidr(ip, c))
}

const CDN_CHAIN: &str = "KANKI-XRAY-CDN";

/// The TCP ports of inbounds that trust the CDN's header for the user's address (`trustedXForwardedFor`): only
/// the CDN may reach them, or anyone could write that header and pass for any address
fn cdn_ports(config: &Value) -> Vec<u16> {
    let mut v: Vec<u16> = config["inbounds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|ib| {
            ib["streamSettings"]["sockopt"]["trustedXForwardedFor"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        })
        .filter(|ib| {
            !matches!(
                ib["listen"].as_str(),
                Some("127.0.0.1") | Some("::1") | Some("localhost")
            )
        })
        .filter_map(|ib| {
            ib["port"]
                .as_u64()
                .and_then(|p| u16::try_from(p).ok())
                .filter(|p| *p > 0)
        })
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// The CDN chain for one tool, as `iptables -S` prints it: each CDN-only port takes the CDN's addresses
/// (RETURN: the rest of the firewall decides) and drops every other one
fn cdn_chain_rules(ports: &[u16], v6: bool) -> Vec<String> {
    let mut v = vec![format!("-N {}", CDN_CHAIN)];
    for p in ports {
        for net in if v6 { CDN_V6 } else { CDN_V4 } {
            v.push(format!(
                "-A {} -s {} -p tcp -m tcp --dport {} -j RETURN",
                CDN_CHAIN, net, p
            ));
        }
        v.push(format!(
            "-A {} -p tcp -m tcp --dport {} -j DROP",
            CDN_CHAIN, p
        ));
    }
    v
}

/// 3.85: the ports of inbounds that trust the CDN's header take connections only from the CDN (a chain of its
/// own ahead of the firewall); no such inbound, no chain
fn cdn_guard(config: &Value) -> Result<(), String> {
    let ports = cdn_ports(config);
    let every: &[crate::isolate::Jump] = &[&[]];
    let mut errs = vec![];
    for (t, v6) in [("iptables", false), ("ip6tables", true)] {
        if !run(t, &["-V"], QUICK).0 {
            continue;
        }
        let r = if ports.is_empty() {
            crate::isolate::remove_chain(t, "INPUT", CDN_CHAIN, every)
        } else {
            crate::isolate::ensure_chain(t, "INPUT", CDN_CHAIN, &cdn_chain_rules(&ports, v6), every)
                .and_then(|_| crate::isolate::top_jumps(t, "INPUT", CDN_CHAIN, every))
        };
        if let Err(e) = r {
            errs.push(e);
        }
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(format!("the CDN-only ports: {}", errs.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_loopback_guard_lets_through_only_what_the_config_needs() {
        let r = super::lo_chain_rules(&[53, 2002]);
        assert_eq!(r.len(), 5);
        assert_eq!(
            r[0].join(" "),
            "-A KANKI-XRAY-LO -p tcp --dport 53 -j RETURN"
        );
        assert_eq!(
            r.last().map(|x| x.join(" ")),
            Some("-A KANKI-XRAY-LO -j REJECT".to_string())
        );
        // 0.0.0.0 and :: reach this server too
        let all: Vec<&str> = super::LO_DESTS
            .iter()
            .flat_map(|(_, d)| d.iter().copied())
            .collect();
        for d in ["127.0.0.0/8", "0.0.0.0/8", "::1/128", "::/128"] {
            assert!(all.contains(&d), "{}", d);
        }
        assert!(super::lo_match("::/128")
            .join(" ")
            .contains("--path system.slice/kanki-xray.service"));
    }

    /// 3.85: an inbound that trusts the CDN's header is reachable from the CDN only; the others are not touched
    #[test]
    fn only_the_cdn_reaches_an_inbound_that_trusts_its_header() {
        let c = serde_json::json!({ "inbounds": [
            { "port": 2053, "streamSettings": { "network": "ws", "sockopt": { "trustedXForwardedFor": ["CF-Connecting-IP"] } } },
            { "port": 443, "streamSettings": { "network": "tcp", "security": "reality" } },
            { "port": 8080, "listen": "127.0.0.1", "streamSettings": { "sockopt": { "trustedXForwardedFor": ["CF-Connecting-IP"] } } },
            { "port": 2083, "streamSettings": { "sockopt": { "trustedXForwardedFor": [] } } }
        ] });
        assert_eq!(super::cdn_ports(&c), vec![2053]);
        let r = super::cdn_chain_rules(&[2053], false);
        assert_eq!(r[0], "-N KANKI-XRAY-CDN");
        assert!(r.contains(
            &"-A KANKI-XRAY-CDN -s 173.245.48.0/20 -p tcp -m tcp --dport 2053 -j RETURN"
                .to_string()
        ));
        assert_eq!(
            r.last().map(String::as_str),
            Some("-A KANKI-XRAY-CDN -p tcp -m tcp --dport 2053 -j DROP")
        );
        assert!(super::cdn_chain_rules(&[2053], true)
            .iter()
            .any(|x| x.contains("2606:4700::/32")));
        assert!(super::cdn_ports(&serde_json::Value::Null).is_empty());
        // the CDN's edges are not devices
        assert!(
            super::cdn_edge("104.16.1.1")
                && super::cdn_edge("2606:4700::1")
                && !super::cdn_edge("5.6.7.8")
        );
    }

    /// A reboot loses the rules while the config stays: a round puts them back, a round that finds them right writes
    /// nothing (the counters of the rules survive it), and a config that does not read takes nothing away
    #[test]
    #[ignore]
    fn the_kernel_gets_the_cdn_guard_back() {
        let conf = || {
            serde_json::json!({ "inbounds": [{ "port": 2053,
                "streamSettings": { "sockopt": { "trustedXForwardedFor": ["CF-Connecting-IP"] } } }] })
        };
        let tools = [("iptables", false), ("ip6tables", true)];
        let ipt = |t: &str, a: &[&str]| {
            crate::isolate::run(t, a).unwrap_or_else(|e| panic!("{}", e));
        };
        let check = || {
            for (t, v6) in tools {
                assert_eq!(
                    crate::isolate::listed(t, super::CDN_CHAIN),
                    Some(super::cdn_chain_rules(&[2053], v6)),
                    "{}",
                    t
                );
                assert_eq!(
                    crate::isolate::listed(t, "INPUT")
                        .and_then(|r| r.into_iter().find(|l| l.starts_with("-A "))),
                    Some(format!("-A INPUT -j {}", super::CDN_CHAIN)),
                    "{}",
                    t
                );
            }
        };
        super::heal(conf);
        check();
        // the reboot
        for (t, _) in tools {
            ipt(t, &["-F"]);
            ipt(t, &["-X"]);
        }
        super::heal(conf);
        check();
        let last = (super::CDN_V4.len() + 1).to_string();
        let drop = "-p tcp -m tcp --dport 2053 -j DROP -c 7 420";
        let mut a = vec!["-R", super::CDN_CHAIN, &last];
        a.extend(drop.split(' '));
        ipt("iptables", &a);
        super::heal(conf);
        let out = crate::sys::run_env("iptables", &["-v", "-S", super::CDN_CHAIN], &[], 10).1;
        assert!(out.contains("-c 7 420"), "rebuilt: {}", out);
        super::heal(|| serde_json::Value::Null);
        check();
        // Xray is gone from this server: nothing of it stays
        super::set(None).expect("removed");
        for (t, _) in tools {
            assert_eq!(crate::isolate::listed(t, super::CDN_CHAIN), None);
        }
    }

    #[test]
    fn the_ports_the_config_needs_stay_open() {
        let c = serde_json::json!({
            "inbounds": [{ "settings": { "fallbacks": [{ "dest": 8080 }, { "dest": "127.0.0.1:2002" }, { "dest": "80" }, { "dest": "1.2.3.4:443" }, { "dest": 10085 }] } }],
            "outbounds": [{ "settings": { "address": "127.0.0.1", "port": 1080 } }, { "settings": { "address": "8.8.8.8", "port": 9 } }, { "settings": { "redirect": "127.0.0.1:7000" } }],
            "dns": { "servers": ["1.1.1.1", "127.0.0.1:5353", "https://localhost:8053/dns-query", { "address": "127.0.0.1", "port": 5300 }, "https://dns.google/dns-query"] }
        });
        // the API port never, an outside address never
        assert_eq!(
            super::loopback_ports(&c),
            vec![53, 80, 1080, 2002, 5300, 5353, 7000, 8053, 8080]
        );
    }
}
