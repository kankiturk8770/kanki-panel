//! The connection limit's firewall: extra devices on one WireGuard / AmneziaWG config are dropped by address.
//!
//! 3.87: the blocked addresses live in ipsets (`hash:ip,port`, one per core and address family), and the
//! `KANKI-LIMIT` chain holds one fixed rule per core that matches the set. Every incoming UDP packet costs one
//! hash lookup however many devices are blocked (before: one rule per device, read in order for every packet).
//! A new list replaces the old one atomically (`ipset restore`: fill a fresh set, `swap`, destroy the old);
//! the chain itself only changes when a core's listen port does.
use std::net::SocketAddr;

const CHAIN: &str = "KANKI-LIMIT";
/// The chain sees UDP coming in (both VPN ports), ahead of any rule that is not Kanki's: a firewall rule that
/// accepts the VPN port first would let a dropped device through
const JUMPS: [crate::isolate::Jump<'static>; 1] = [&["-p", "udp"]];
const PROTOS: [&str; 2] = ["wg", "awg"];
/// How the name of every set of the limit begins
const SETS: &str = "kanki-lim-";
/// Most addresses one set holds (ipset's own default); a longer list fails loudly instead of being cut
const MAX_BLOCKED: usize = 65_536;

/// Addresses blocked by the connection limit (extra devices on one config): "proto address". Blocking.
pub fn set_blocked(list: &[String]) {
    // None until the first success: after a restart (or a failed round) the sets are rebuilt even when nothing
    // is blocked, so an address left from before does not stay forever
    static LAST: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);
    let mut want: Vec<String> = list
        .iter()
        .filter(|x| entry(x).is_some())
        .cloned()
        .collect();
    want.sort();
    want.dedup();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let same = last.as_ref() == Some(&want);
    match apply(&want, same) {
        Ok(()) => *last = Some(want),
        Err(e) => {
            *last = None;
            eprintln!(
                "connection limit: the firewall was not set (tried again on the next round): {}",
                e
            );
        }
    }
}

fn apply(want: &[String], same: bool) -> Result<(), String> {
    if !crate::sys::apt_ensure("connection limit", "ipset", || crate::sys::have("ipset")) {
        return Err("ipset is not installed and could not be installed".into());
    }
    let ports: Vec<(&str, u16)> = PROTOS
        .iter()
        .filter_map(|p| crate::wg::port_of(p).map(|n| (*p, n)))
        .collect();
    let mut errs = vec![];
    for (t, v6) in [("iptables", false), ("ip6tables", true)] {
        if !crate::isolate::tool_here(t) {
            continue;
        }
        // the sets go first: a rule can only name a set that exists
        let sets = if same {
            Ok(())
        } else {
            restore(&restore_script(want, v6))
        };
        let done = sets
            .and_then(|_| {
                crate::isolate::ensure_chain(t, "INPUT", CHAIN, &chain_rules(&ports, v6), &JUMPS)
            })
            .and_then(|_| crate::isolate::top_jumps(t, "INPUT", CHAIN, &JUMPS));
        if let Err(e) = done {
            errs.push(e);
        }
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs.join("; "))
    }
}

/// The chain and every set of the limit go from this server (its VPN part was removed). Blocking.
pub fn clear() -> Result<(), String> {
    for t in ["iptables", "ip6tables"] {
        if crate::isolate::tool_here(t) {
            crate::isolate::remove_chain(t, "INPUT", CHAIN, &JUMPS)?;
        }
    }
    if !crate::sys::have("ipset") {
        return Ok(());
    }
    let (ok, out) = crate::sys::run("ipset", &["list", "-n"], 30);
    if !ok {
        return Err(format!("ipset list: {}", crate::sys::last_line(&out)));
    }
    for name in out.lines().map(str::trim).filter(|n| n.starts_with(SETS)) {
        let (ok, out) = crate::sys::run("ipset", &["destroy", name], 30);
        if !ok {
            return Err(format!(
                "ipset destroy {}: {}",
                name,
                crate::sys::last_line(&out)
            ));
        }
    }
    Ok(())
}

fn set_name(proto: &str, v6: bool) -> String {
    format!("{}{}{}", SETS, proto, if v6 { 6 } else { 4 })
}

/// The address of a device of its own ("1.2.3.4:5678"): on the internet. None: loopback, a private or a carrier-grade NAT
/// address, where a tunnel hands over the packets of many users. Its ports are the tunnel's: the next one it gives such a
/// port to is somebody else, so nothing from there is ever blocked.
pub fn own_address(at: &str) -> Option<SocketAddr> {
    let a: SocketAddr = at.parse().ok()?;
    crate::util::public_ip(a.ip()).then(|| SocketAddr::new(a.ip().to_canonical(), a.port()))
}

/// "wg 1.2.3.4:5678" -> ("wg", false, "1.2.3.4,udp:5678"); anything else is not an address to block
fn entry(x: &str) -> Option<(&'static str, bool, String)> {
    let (proto, at) = x.split_once(' ')?;
    let proto = PROTOS.into_iter().find(|p| *p == proto)?;
    let sa = own_address(at)?;
    Some((
        proto,
        sa.is_ipv6(),
        format!("{},udp:{}", sa.ip(), sa.port()),
    ))
}

/// The chain as `iptables -S` prints it: one rule per core whose listen port is known (no port, no rule: it
/// would drop that address on every port)
fn chain_rules(ports: &[(&str, u16)], v6: bool) -> Vec<String> {
    let mut r = vec![format!("-N {}", CHAIN)];
    r.extend(ports.iter().map(|(p, port)| {
        format!(
            "-A {} -p udp -m udp --dport {} -m set --match-set {} src,src -j DROP",
            CHAIN,
            port,
            set_name(p, v6)
        )
    }));
    r
}

/// One `ipset restore` input that replaces both cores' sets of one family at once
fn restore_script(want: &[String], v6: bool) -> String {
    let family = if v6 { "inet6" } else { "inet" };
    let mut s = String::new();
    for p in PROTOS {
        let (name, new) = (set_name(p, v6), format!("{}-n", set_name(p, v6)));
        for n in [&name, &new] {
            s.push_str(&format!(
                "create {} hash:ip,port family {} maxelem {} -exist\n",
                n, family, MAX_BLOCKED
            ));
        }
        s.push_str(&format!("flush {}\n", new));
        for (_, _, e) in want
            .iter()
            .filter_map(|x| entry(x))
            .filter(|(pp, f, _)| *pp == p && *f == v6)
        {
            s.push_str(&format!("add {} {}\n", new, e));
        }
        s.push_str(&format!("swap {} {}\ndestroy {}\n", new, name, new));
    }
    s
}

fn restore(script: &str) -> Result<(), String> {
    let dir = tempfile_dir()?;
    let path = dir.join("restore");
    std::fs::write(&path, script).map_err(|e| format!("ipset input: {}", e))?;
    let p = path.to_string_lossy().to_string();
    let (ok, out) = crate::sys::run_env("ipset", &["restore", "-file", &p], &[], 30);
    if let Err(e) = std::fs::remove_dir_all(&dir) {
        eprintln!("connection limit: {}: {}", dir.display(), e);
    }
    if ok {
        Ok(())
    } else {
        Err(format!("ipset restore: {}", crate::sys::last_line(&out)))
    }
}

/// A fresh private directory for the restore input (0700, a new name each time)
fn tempfile_dir() -> Result<std::path::PathBuf, String> {
    use std::os::unix::fs::DirBuilderExt;
    let d = std::env::temp_dir().join(format!("kanki-limit-{}", crate::util::rand_token(16)));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&d)
        .map_err(|e| format!("{}: {}", d.display(), e))?;
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_real_address_of_a_known_core_becomes_an_entry() {
        assert!(entry("wg 1.2.3.4:5; rm -rf /").is_none());
        assert!(entry("xray 1.2.3.4:5").is_none());
        assert!(entry("wg 1.2.3.4").is_none());
        assert!(entry("wg 1.2.3.4:5\nflush kanki-lim-wg4").is_none());
        assert_eq!(
            entry("wg 1.2.3.4:5678"),
            Some(("wg", false, "1.2.3.4,udp:5678".into()))
        );
        assert_eq!(
            entry("awg [2001:db8::1]:9"),
            Some(("awg", true, "2001:db8::1,udp:9".into()))
        );
    }

    /// Behind a tunnel an address stands for many users, one after another on the same port: also a panel that still sends
    /// one shuts nobody out
    #[test]
    fn the_far_end_of_a_tunnel_is_never_blocked() {
        for at in [
            "127.0.0.1:40000",
            "10.88.3.2:40000",
            "100.64.0.9:40000",
            "172.16.5.1:40000",
            "192.168.1.1:40000",
            "169.254.1.1:40000",
            "[::1]:40000",
            "[fd00::1]:40000",
            "[fe80::1]:40000",
            "[::ffff:10.0.0.1]:40000",
        ] {
            let x = format!("wg {}", at);
            assert!(entry(&x).is_none(), "{}", at);
            let s = format!(
                "{}{}",
                restore_script(std::slice::from_ref(&x), false),
                restore_script(&[x], true)
            );
            assert!(!s.contains("\nadd "), "{}", s);
        }
        assert_eq!(
            own_address("[::ffff:1.2.3.4]:5").map(|a| a.to_string()),
            Some("1.2.3.4:5".into())
        );
    }

    #[test]
    fn a_core_without_a_listen_port_gets_no_rule() {
        let r = chain_rules(&[("wg", 51820)], false);
        assert_eq!(
            r,
            vec![
                "-N KANKI-LIMIT".to_string(),
                "-A KANKI-LIMIT -p udp -m udp --dport 51820 -m set --match-set kanki-lim-wg4 src,src -j DROP"
                    .to_string()
            ]
        );
        assert_eq!(chain_rules(&[], true), vec!["-N KANKI-LIMIT".to_string()]);
    }

    #[test]
    fn a_new_list_is_swapped_in_whole_and_each_family_gets_only_its_own() {
        let want = vec![
            "wg 1.2.3.4:5678".to_string(),
            "awg [2001:db8::1]:9".to_string(),
            "bad".to_string(),
        ];
        let s4 = restore_script(&want, false);
        assert!(s4.contains("add kanki-lim-wg4-n 1.2.3.4,udp:5678\n"));
        assert!(!s4.contains("2001:db8"));
        assert!(s4.contains("flush kanki-lim-awg4-n\nswap kanki-lim-awg4-n kanki-lim-awg4\n"));
        assert_eq!(s4.matches("swap ").count(), 2);
        let s6 = restore_script(&want, true);
        assert!(s6.contains("family inet6"));
        assert!(s6.contains("add kanki-lim-awg6-n 2001:db8::1,udp:9\n"));
        assert!(!s6.contains("1.2.3.4"));
    }

    /// The real tools: blocked addresses go in, an emptied list takes them out, the chain matches the set.
    /// Needs root, iptables and ipset (`scripts/kernel_tests.sh`).
    #[test]
    #[ignore]
    fn the_kernel_takes_the_sets_and_the_rule() {
        let a = vec!["wg 192.0.2.7:4242".to_string()];
        restore(&restore_script(&a, false)).expect("restore");
        let (_, out) = crate::sys::run_env("ipset", &["list", "kanki-lim-wg4"], &[], 10);
        assert!(out.contains("192.0.2.7,udp:4242"), "{}", out);
        crate::isolate::ensure_chain(
            "iptables",
            "INPUT",
            CHAIN,
            &chain_rules(&[("wg", 51820)], false),
            &JUMPS,
        )
        .expect("chain");
        crate::isolate::top_jumps("iptables", "INPUT", CHAIN, &JUMPS).expect("jump");
        // the device is kept off its core and nothing else: Hysteria2, DNS and the tunnels answer the same address and port
        let (ok, out) = crate::sys::run_env(
            "ip",
            &["address", "add", "192.0.2.7/32", "dev", "lo"],
            &[],
            10,
        );
        assert!(ok, "{}", out);
        let from = std::net::UdpSocket::bind("192.0.2.7:4242").expect("the device");
        let hears = |port: u16| {
            let s = std::net::UdpSocket::bind(("127.0.0.1", port)).expect("a service");
            s.set_read_timeout(Some(std::time::Duration::from_millis(500)))
                .expect("a limit");
            from.send_to(b"x", ("127.0.0.1", port)).expect("sent");
            s.recv_from(&mut [0u8; 8]).is_ok()
        };
        assert!(!hears(51820), "the blocked device reached its core");
        assert!(
            hears(8443) && hears(53),
            "it was kept off other services too"
        );
        restore(&restore_script(&[], false)).expect("restore empty");
        assert!(hears(51820), "unblocked, and still kept out");
        let (_, out) = crate::sys::run_env("ipset", &["list", "kanki-lim-wg4"], &[], 10);
        assert!(!out.contains("192.0.2.7"), "{}", out);
        // the chain still names the set, so destroying it is refused while the rule is there
        let (gone, _) = crate::sys::run_env("ipset", &["destroy", "kanki-lim-wg4"], &[], 10);
        assert!(!gone);
        // the server was deleted in the panel: the rule, the chain and the sets go together
        clear().expect("clear");
        let (_, out) = crate::sys::run_env("ipset", &["list", "-n"], &[], 10);
        assert!(!out.contains(SETS), "{}", out);
        assert_eq!(crate::isolate::listed("iptables", CHAIN), None);
        clear().expect("nothing to do");
    }
}
