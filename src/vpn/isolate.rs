//! VPN users never reach this server's management ports or private networks through the kernel cores
//! (3.68). Hysteria2 (ACL) and Xray (routing) refuse those destinations
//! themselves; WireGuard and AmneziaWG users' packets are plain kernel traffic, so `iptables`/`ip6tables` do it:
//!
//! * `KANKI-ISO-IN` (INPUT, from `wg0`/`awg0`), an allowlist since 3.85: replies (ESTABLISHED,RELATED), DNS (53),
//!   the public HTTPS ports (443 and the panel's `HTTPS_PORT`) and ping reach this server; everything else
//!   from the VPN to the server itself is dropped (no list of management ports to keep up to date).
//! * `KANKI-ISO-FWD` (FORWARD, from `wg0`/`awg0`): private, CGNAT, link-local, multicast and IPv4-mapped IPv6
//!   destinations (other machines of the provider, cloud metadata at 169.254.169.254) are dropped.
//!
//! A chain that differs from what it should be is built in full under a second name, its jumps are put in front
//! of the old ones, the old chain goes and the new one takes its name: there is never a moment without the
//! rules. The jumps stay ahead of every rule that is not Kanki's (a ufw reload that moved or dropped them is
//! repaired on the next sync). Arguments are passed as arrays, never through a shell.
use std::collections::HashMap;
use std::process::Command;

const IN_CHAIN: &str = "KANKI-ISO-IN";
const FWD_CHAIN: &str = "KANKI-ISO-FWD";
/// The name a chain is built under before it takes the place of the old one
const NEW_SUFFIX: &str = "-NEW";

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
const PRIVATE_V6: &[&str] = &[
    "::/128",
    "::1/128",
    "::ffff:0:0/96",
    "64:ff9b::/96",
    "fc00::/7",
    "fe80::/10",
    "ff00::/8",
];

/// The TCP ports users may open on this server through the VPN: 443 and the panel's HTTPS port (their
/// subscription and account pages)
pub fn public_https_ports(env: &HashMap<String, String>) -> Vec<u16> {
    let mut v = vec![443u16];
    if let Some(p) = env
        .get("HTTPS_PORT")
        .and_then(|p| p.trim().parse::<u16>().ok())
        .filter(|p| *p > 0)
    {
        v.push(p);
    }
    v.sort_unstable();
    v.dedup();
    v
}

/// The rules of both chains for one tool, in the form `iptables -S <chain>` prints them
pub fn rules(v6: bool, https: &[u16]) -> (Vec<String>, Vec<String>) {
    let c = IN_CHAIN;
    let mut inp = vec![
        format!("-N {}", c),
        format!(
            "-A {} -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT",
            c
        ),
        format!("-A {} -p udp -m udp --dport 53 -j ACCEPT", c),
        format!("-A {} -p tcp -m tcp --dport 53 -j ACCEPT", c),
    ];
    for p in https {
        inp.push(format!("-A {} -p tcp -m tcp --dport {} -j ACCEPT", c, p));
    }
    // HTTP/3 of the public site
    inp.push(format!("-A {} -p udp -m udp --dport 443 -j ACCEPT", c));
    inp.push(if v6 {
        format!("-A {} -p ipv6-icmp -m icmp6 --icmpv6-type 128 -j ACCEPT", c)
    } else {
        format!("-A {} -p icmp -m icmp --icmp-type 8 -j ACCEPT", c)
    });
    inp.push(format!("-A {} -j DROP", c));
    let mut fwd = vec![format!("-N {}", FWD_CHAIN)];
    for net in if v6 { PRIVATE_V6 } else { PRIVATE_V4 } {
        fwd.push(format!("-A {} -d {} -j DROP", FWD_CHAIN, net));
    }
    (inp, fwd)
}

/// The same rules under another chain name
fn renamed(want: &[String], from: &str, to: &str) -> Vec<String> {
    want.iter()
        .map(|r| {
            let mut w: Vec<&str> = r.split_whitespace().collect();
            if w.len() >= 2 && w[1] == from {
                w[1] = to;
            }
            w.join(" ")
        })
        .collect()
}

pub fn tool_here(t: &str) -> bool {
    Command::new(t)
        .arg("-V")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Runs `t -w <args>`: Err with what it said when it fails
pub fn run(t: &str, args: &[&str]) -> Result<(), String> {
    let o = Command::new(t)
        .arg("-w")
        .args(args)
        .output()
        .map_err(|e| format!("{}: {}", t, e))?;
    if o.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{} {}: {}",
            t,
            args.join(" "),
            String::from_utf8_lossy(&o.stderr).trim()
        ))
    }
}

/// `t -S <chain>` (None when there is no such chain)
pub fn listed(t: &str, chain: &str) -> Option<Vec<String>> {
    let o = Command::new(t).args(["-w", "-S", chain]).output().ok()?;
    o.status.success().then(|| {
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(|l| l.trim().to_string())
            .collect()
    })
}

/// One jump from a parent chain: its match (`["-i", "wg0"]`, or nothing for every packet)
pub type Jump<'a> = &'a [&'a str];

/// The jumps of the isolation chains: one per VPN interface
const IFACE_JUMPS: [Jump<'static>; 2] = [&["-i", "wg0"], &["-i", "awg0"]];

/// A jump as `iptables -S` prints it
fn jump_line(parent: &str, m: Jump, chain: &str) -> String {
    let mut w = vec!["-A", parent];
    w.extend_from_slice(m);
    w.extend(["-j", chain]);
    w.join(" ")
}

fn jump_args<'a>(
    op: &'a str,
    parent: &'a str,
    m: Jump<'a>,
    chain: &'a str,
    at: Option<&'a str>,
) -> Vec<&'a str> {
    let mut a = vec![op, parent];
    a.extend(at);
    a.extend_from_slice(m);
    a.extend(["-j", chain]);
    a
}

/// What has to change so that `parent` has each jump to `chain` before any rule that is not Kanki's:
/// (indexes of the jumps to put on top, rule numbers to delete afterwards, highest first). `rules` are
/// `-S <parent>` lines.
pub fn top_jump_plan(
    rules: &[String],
    parent: &str,
    chain: &str,
    jumps: &[Jump],
) -> (Vec<usize>, Vec<usize>) {
    let ours: Vec<String> = jumps.iter().map(|m| jump_line(parent, m, chain)).collect();
    let numbered: Vec<&String> = rules.iter().filter(|r| r.starts_with("-A ")).collect();
    // the Kanki rules at the very top (jumps to KANKI-* chains)
    let head = numbered
        .iter()
        .take_while(|r| {
            r.split_whitespace()
                .last()
                .is_some_and(|j| j.starts_with("KANKI-"))
        })
        .count();
    let add: Vec<usize> = (0..jumps.len())
        .filter(|i| !numbered[..head].iter().any(|r| **r == ours[*i]))
        .collect();
    // after the new ones go in at 1, every rule moves down by add.len(); the copies below the Kanki head go
    let mut del: Vec<usize> = numbered
        .iter()
        .enumerate()
        .filter(|(n, r)| *n >= head && ours.contains(r))
        .map(|(n, _)| n + 1 + add.len())
        .collect();
    del.sort_unstable_by(|a, b| b.cmp(a));
    (add, del)
}

/// Every jump to `chain` stands before any rule of `parent` that is not Kanki's
pub fn top_jumps(t: &str, parent: &str, chain: &str, jumps: &[Jump]) -> Result<(), String> {
    let rules = listed(t, parent).ok_or_else(|| format!("{} -S {} failed", t, parent))?;
    let (add, del) = top_jump_plan(&rules, parent, chain, jumps);
    for i in add.iter().rev() {
        run(t, &jump_args("-I", parent, jumps[*i], chain, Some("1")))?;
    }
    for n in del {
        run(t, &["-D", parent, &n.to_string()])?;
    }
    Ok(())
}

/// Removes every jump from `parent` to `chain`
fn drop_jumps(t: &str, parent: &str, chain: &str, jumps: &[Jump]) -> Result<(), String> {
    for m in jumps {
        while run(t, &jump_args("-C", parent, m, chain, None)).is_ok() {
            run(t, &jump_args("-D", parent, m, chain, None))?;
        }
    }
    Ok(())
}

/// `chain` and its jumps from `parent` are gone
pub fn remove_chain(t: &str, parent: &str, chain: &str, jumps: &[Jump]) -> Result<(), String> {
    drop_jumps(t, parent, chain, jumps)?;
    if listed(t, chain).is_some() {
        run(t, &["-F", chain])?;
        run(t, &["-X", chain])?;
    }
    Ok(())
}

/// `chain` holds exactly `want` (`-S` lines, the first `-N <chain>`), rebuilt under a second name and swapped in
/// when it does not, with its jumps from `parent`
pub fn ensure_chain(
    t: &str,
    parent: &str,
    chain: &str,
    want: &[String],
    jumps: &[Jump],
) -> Result<(), String> {
    if listed(t, chain).as_deref() == Some(want) {
        return Ok(());
    }
    let tmp = format!("{}{}", chain, NEW_SUFFIX);
    // a half-made chain from a run that stopped
    remove_chain(t, parent, &tmp, jumps)?;
    run(t, &["-N", &tmp])?;
    for r in renamed(want, chain, &tmp).iter().skip(1) {
        let a: Vec<&str> = r.split_whitespace().collect();
        if let Err(e) = run(t, &a) {
            // the old chain keeps working; the new one goes
            if let Err(e2) = run(t, &["-F", &tmp]).and_then(|_| run(t, &["-X", &tmp])) {
                eprintln!("isolate: {}", e2);
            }
            return Err(e);
        }
    }
    for m in jumps.iter().rev() {
        run(t, &jump_args("-I", parent, m, &tmp, Some("1")))?;
    }
    remove_chain(t, parent, chain, jumps)?;
    run(t, &["-E", &tmp, chain])
}

/// Puts both chains and their jumps in place (only what is missing or different). Blocking.
pub fn apply(env: &HashMap<String, String>) -> Result<(), String> {
    let https = public_https_ports(env);
    let mut errs = Vec::new();
    for (t, v6) in [("iptables", false), ("ip6tables", true)] {
        if !tool_here(t) {
            continue;
        }
        let (inp, fwd) = rules(v6, &https);
        for (parent, chain, want) in [("INPUT", IN_CHAIN, &inp), ("FORWARD", FWD_CHAIN, &fwd)] {
            if let Err(e) = ensure_chain(t, parent, chain, want, &IFACE_JUMPS)
                .and_then(|_| top_jumps(t, parent, chain, &IFACE_JUMPS))
            {
                errs.push(e);
            }
        }
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs.join("; "))
    }
}

/// Both chains and their jumps go from this server (its VPN part was removed). Blocking.
pub fn clear() -> Result<(), String> {
    for t in ["iptables", "ip6tables"] {
        if tool_here(t) {
            remove_chain(t, "INPUT", IN_CHAIN, &IFACE_JUMPS)?;
            remove_chain(t, "FORWARD", FWD_CHAIN, &IFACE_JUMPS)?;
        }
    }
    Ok(())
}

/// The IPv4 rules (the only addresses the VPN's users have) are whole and stand where nothing goes past them. Blocking.
pub fn stands(env: &HashMap<String, String>) -> bool {
    let (inp, fwd) = rules(false, &public_https_ports(env));
    [("INPUT", IN_CHAIN, inp), ("FORWARD", FWD_CHAIN, fwd)]
        .iter()
        .all(|(parent, chain, want)| {
            listed("iptables", chain).as_ref() == Some(want)
                && listed("iptables", parent)
                    .is_some_and(|r| top_jump_plan(&r, parent, chain, &IFACE_JUMPS).0.is_empty())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_dns_https_ping_and_replies_reach_the_server_the_rest_is_dropped() {
        let env: HashMap<String, String> = [
            ("PANEL_PORT", "29332"),
            ("NODE_PORT", "2096"),
            ("HTTPS_PORT", "2053"),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        assert_eq!(public_https_ports(&env), vec![443, 2053]);
        let (inp, fwd) = rules(false, &public_https_ports(&env));
        assert_eq!(
            inp[1],
            "-A KANKI-ISO-IN -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT"
        );
        assert_eq!(
            inp.last().map(String::as_str),
            Some("-A KANKI-ISO-IN -j DROP")
        );
        // nothing but the allowlist is accepted: the panel and agent ports are not named anywhere
        assert!(!inp
            .iter()
            .any(|r| r.contains("29332") || r.contains("2096")));
        for port in ["53", "443", "2053"] {
            assert!(
                inp.iter()
                    .any(|r| r.contains(&format!("-p tcp -m tcp --dport {} -j ACCEPT", port))),
                "{}",
                port
            );
        }
        assert!(inp
            .iter()
            .all(|r| r.starts_with("-N ") || r.ends_with("-j ACCEPT") || r.ends_with("-j DROP")));
        assert!(fwd
            .iter()
            .any(|r| r == "-A KANKI-ISO-FWD -d 169.254.0.0/16 -j DROP"));
        let (i6, f6) = rules(true, &[443]);
        assert!(
            i6.iter().any(|r| r.contains("ipv6-icmp"))
                && !i6.iter().any(|r| r.contains("-p icmp "))
        );
        for net in ["::/128", "::ffff:0:0/96", "ff00::/8", "fe80::/10"] {
            assert!(
                f6.iter()
                    .any(|r| r.contains(&format!("-d {} -j DROP", net))),
                "{}",
                net
            );
        }
        assert!(!f6.iter().any(|r| r.contains("10.0.0.0/8")));
        // built under the second name, rule for rule
        let tmp = renamed(&inp, IN_CHAIN, "KANKI-ISO-IN-NEW");
        assert_eq!(tmp.len(), inp.len());
        assert!(tmp
            .iter()
            .all(|r| r.split_whitespace().nth(1) == Some("KANKI-ISO-IN-NEW")));
    }

    /// The real tool: `stands` only says yes to the whole set of rules, in its place. Needs root and iptables
    /// (`scripts/kernel_tests.sh`).
    #[test]
    #[ignore]
    fn the_kernel_keeps_the_users_off_the_private_networks() {
        let env = HashMap::new();
        let ipt = |a: &[&str]| run("iptables", a).unwrap_or_else(|e| panic!("{}", e));
        assert!(!stands(&env), "nothing is there yet");
        apply(&env).expect("apply");
        assert!(stands(&env));
        assert!(listed("iptables", FWD_CHAIN)
            .is_some_and(|r| r.contains(&"-A KANKI-ISO-FWD -d 169.254.0.0/16 -j DROP".into())));
        // a rule of someone else in front of the jumps lets packets past them
        ipt(&["-I", "FORWARD", "1", "-j", "ACCEPT"]);
        assert!(!stands(&env));
        apply(&env).expect("again");
        assert!(stands(&env));
        ipt(&["-F", IN_CHAIN]);
        assert!(!stands(&env));
        apply(&env).expect("whole again");
        assert!(stands(&env));
        // the server was deleted in the panel: only the rule of someone else is left
        clear().expect("clear");
        let left: Vec<String> = ["INPUT", "FORWARD"]
            .iter()
            .flat_map(|c| listed("iptables", c).unwrap_or_default())
            .collect();
        assert_eq!(
            left,
            [
                "-P INPUT ACCEPT",
                "-P FORWARD ACCEPT",
                "-A FORWARD -j ACCEPT"
            ]
        );
        assert_eq!(listed("iptables", IN_CHAIN), None);
        assert_eq!(listed("iptables", FWD_CHAIN), None);
        clear().expect("nothing to do");
    }

    #[test]
    fn the_jumps_go_on_top_and_their_lower_copies_go() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // already on top (behind another Kanki jump): nothing to do
        let ok = s(&[
            "-P INPUT ACCEPT",
            "-A INPUT -j KANKI-LIMIT",
            "-A INPUT -i wg0 -j KANKI-ISO-IN",
            "-A INPUT -i awg0 -j KANKI-ISO-IN",
            "-A INPUT -j ufw-before-input",
        ]);
        assert_eq!(
            top_jump_plan(&ok, "INPUT", "KANKI-ISO-IN", &IFACE_JUMPS),
            (vec![], vec![])
        );
        // ufw put its chain in front: both go in again at 1 and the old ones (rules 2 and 3, now 4 and 5) go
        let moved = s(&[
            "-P INPUT ACCEPT",
            "-A INPUT -j ufw-before-input",
            "-A INPUT -i wg0 -j KANKI-ISO-IN",
            "-A INPUT -i awg0 -j KANKI-ISO-IN",
        ]);
        assert_eq!(
            top_jump_plan(&moved, "INPUT", "KANKI-ISO-IN", &IFACE_JUMPS),
            (vec![0, 1], vec![5, 4])
        );
        // one missing
        let half = s(&[
            "-P INPUT ACCEPT",
            "-A INPUT -i wg0 -j KANKI-ISO-IN",
            "-A INPUT -j ACCEPT",
        ]);
        assert_eq!(
            top_jump_plan(&half, "INPUT", "KANKI-ISO-IN", &IFACE_JUMPS),
            (vec![1], vec![])
        );
        // a jump that matches every packet
        let all = s(&[
            "-P INPUT ACCEPT",
            "-A INPUT -j ufw-before-input",
            "-A INPUT -j KANKI-XRAY-CDN",
        ]);
        assert_eq!(
            top_jump_plan(&all, "INPUT", "KANKI-XRAY-CDN", &[&[]]),
            (vec![0], vec![3])
        );
    }
}
