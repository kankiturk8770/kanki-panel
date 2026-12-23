//! Which open ports something uses, and what
use super::*;

/// Does anything use the open rule `r`: a rule of `need` inside it, or a program that listens there (`live`)
pub(super) fn used(r: &str, need: &[(u16, u16, bool)], live: &HashSet<(u16, bool)>) -> bool {
    let Some((a, b, udp)) = span(r) else {
        return true;
    };
    need.iter().any(|n| n.2 == udp && n.0 <= b && a <= n.1)
        || live.iter().any(|(p, u)| *u == udp && (a..=b).contains(p))
}

/// The open rules nothing uses, from `ufw status`: no owner, no core, no program and not SSH
pub(super) fn unused_of(status: &str, st: &State) -> Vec<String> {
    let ssh = ssh_ports();
    let mut need: Vec<(u16, u16, bool)> = needed(st).iter().filter_map(|r| span(r)).collect();
    need.extend(ssh.iter().map(|p| (*p, *p, false)));
    // a user's UDP flow through Xray or Hysteria2 must not keep a left-over rule open
    let live = crate::certbot::public_listeners()
        .into_iter()
        .filter(|(p, udp, prog, unit)| {
            !(*udp && OUTGOING.contains(p) && (prog == "kernel" || ours(prog, unit)))
        })
        .map(|(p, udp, _, _)| (p, udp))
        .collect();
    status_rules(status)
        .into_iter()
        .filter(|r| !used(r, &need, &live))
        .collect()
}

/// Which of the unused rules are closed by themselves now: the ones Kanki opened or left behind, and every one while the
/// guard is on ("only what is needed stays open"), after they were unused for `IDLE_SECS`. `idle` is brought up to date
pub(super) fn due(st: &mut State, unused: &[String], t: i64) -> Vec<String> {
    st.idle.retain(|r, _| unused.contains(r));
    for r in unused {
        st.idle.entry(r.clone()).or_insert(t);
    }
    unused
        .iter()
        .filter(|r| st.guard.on || st.opened.contains(*r) || kanki_range(r))
        .filter(|r| st.idle.get(*r).is_some_and(|at| t - at >= IDLE_SECS))
        .filter(|r| st.gave_up.get(*r).is_none_or(|at| t - at >= GIVE_UP_SECS))
        .cloned()
        .collect()
}

/// ports that a kernel module or iptables uses without a listening socket (WireGuard / AmneziaWG
/// interfaces, NAT redirects, Docker): never offered for closing
pub(super) fn hidden_users() -> BTreeSet<String> {
    let mut v = BTreeSet::new();
    for tool in ["wg", "awg"] {
        if !crate::sys::have(tool) {
            continue;
        }
        let (ok, out) = crate::sys::run(tool, &["show", "all", "listen-port"], 15);
        if !ok {
            eprintln!(
                "firewall: {} show failed: {}",
                tool,
                crate::sys::last_line(&out)
            );
            continue;
        }
        for p in out
            .lines()
            .filter_map(|l| l.split_whitespace().last()?.parse::<u16>().ok())
        {
            v.insert(rule(p, true));
        }
    }
    let mut nat = String::new();
    for tool in ["iptables", "ip6tables"] {
        if !crate::sys::have(tool) {
            continue;
        }
        // -w: wait for the xtables lock instead of failing (and missing every redirect) while ufw holds it
        let (ok, out) = crate::sys::run(tool, &["-w", "5", "-t", "nat", "-S"], 15);
        if ok {
            nat.push_str(&out);
            nat.push('\n');
        } else {
            eprintln!(
                "firewall: {} -t nat -S failed: {}",
                tool,
                crate::sys::last_line(&out)
            );
        }
    }
    for l in nat.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        let proto = f
            .windows(2)
            .find(|w| w[0] == "-p")
            .map(|w| w[1])
            .unwrap_or("");
        for w in f
            .windows(2)
            .filter(|w| w[0] == "--dport" || w[0] == "--to-ports")
        {
            if let Ok(p) = w[1].parse::<u16>() {
                for pr in ["tcp", "udp"] {
                    if proto.is_empty() || proto == pr {
                        v.insert(format!("{}/{}", p, pr));
                    }
                }
            }
        }
    }
    v
}

/// programs of Kanki (and the services it installs) whose listening ports the guard keeps open
pub(super) const OURS: &[&str] = &["kanki-panel", "caddy", "hysteria", "xray", "sshd"];

/// whether a public listener belongs to Kanki (or SSH)
pub(super) fn ours(prog: &str, unit: &str) -> bool {
    OURS.contains(&prog)
        || unit.starts_with("kanki")
        || matches!(
            unit,
            "caddy.service" | "hysteria-server.service" | "ssh.service" | "sshd.service"
        )
        || unit.starts_with("xray")
}

/// What a listening program or unit is for, in the words the owners use: one port has one reason, not three names
pub(super) fn reason(prog: &str, unit: &str) -> String {
    let u = unit
        .trim_end_matches(".service")
        .trim_end_matches(".socket");
    match if u.is_empty() { prog } else { u } {
        "hysteria" | "hysteria-server" => "hy2",
        "kanki-xray" | "xray" => "xray",
        "kanki-tunnel" | "kanki-tunnel-agent" => "tunnel",
        "kanki-tunnel-controller" => "controller",
        "caddy" => "web",
        "ssh" | "sshd" => "ssh",
        x if x.starts_with("xray") => "xray",
        x => x,
    }
    .to_string()
}

/// the `ListenPort` of a WireGuard / AmneziaWG config
pub(super) fn conf_port(path: &str) -> Option<u16> {
    conf_listen_port(&std::fs::read_to_string(path).ok()?)
}

/// `ListenPort = 51820  # moved` -> 51820
pub(super) fn conf_listen_port(text: &str) -> Option<u16> {
    text.lines().find_map(|l| {
        let (k, v) = l.split('#').next()?.split_once('=')?;
        (k.trim() == "ListenPort")
            .then(|| v.trim().parse().ok())
            .flatten()
    })
}

/// Every port Kanki needs open here, whatever ufw says now: SSH, the cores' configs, the web ports in
/// kanki.env, what Kanki's programs listen on from outside, NAT redirects and every owner's rules.
pub(super) fn needed(st: &State) -> BTreeSet<String> {
    labeled(st).into_keys().collect()
}

/// `needed`, each rule with what it is for (the panel's firewall table, 3.62.0): "ssh", "wg", "awg", "hy2",
/// "panel", "node", an owner ("tunnels", "dns", "xray" …) or the program that listens there
pub(super) fn labeled(st: &State) -> BTreeMap<String, BTreeSet<String>> {
    let mut v: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut add = |r: String, what: &str| {
        v.entry(r).or_default().insert(what.to_string());
    };
    for p in ssh_ports() {
        add(rule(p, false), "ssh");
    }
    // 3.68: a core switched off in the panel (or not allowed by the server's role, e.g. role=panel) keeps its
    // config file but needs no port. Counting it made the guard open 51820/udp and the unused-rule cleanup close
    // it again on every tick ("firewall: closed unused 51820/udp" every ~64 s).
    let off = crate::cores::switched_off();
    for (f, what) in [
        ("/etc/wireguard/wg0.conf", "wg"),
        ("/etc/amnezia/amneziawg/awg0.conf", "awg"),
    ] {
        if off.contains(what) {
            continue;
        }
        if let Some(p) = conf_port(f) {
            add(rule(p, true), what);
        }
    }
    let env = crate::util::load_env("/etc/kanki/kanki.env");
    for (k, udp, what) in [
        ("HY2_PORT", true, "hy2"),
        ("HTTPS_PORT", false, "panel"),
        ("NODE_PUBLIC_PORT", false, "node"),
    ] {
        if off.contains(what) {
            continue;
        }
        if let Some(p) = env
            .get(k)
            .and_then(|p| p.trim().parse::<u16>().ok())
            .filter(|p| *p > 0)
        {
            add(rule(p, udp), what);
        }
    }
    for (port, udp, prog, unit) in crate::certbot::public_listeners() {
        // UDP in the range of outgoing sockets is a user's flow, not a service, also when its socket was closed before its
        // program could be read (it looks like the kernel's then): real services there are named by a config, the
        // kernel's own list (`hidden_users`) or an owner
        if (udp && OUTGOING.contains(&port)) || !(ours(&prog, &unit) || (udp && prog == "kernel")) {
            continue;
        }
        add(rule(port, udp), &reason(&prog, &unit));
    }
    for r in hidden_users() {
        add(r, "nat");
    }
    // 4.0: the ports kanki-tunnel's agent on this machine needs (its own `want` list)
    for r in tunnel_wants() {
        add(r, "tunnel");
    }
    for (o, rs) in &st.owners {
        for r in rs {
            add(r.clone(), o);
        }
    }
    v.retain(|r, _| valid_rule(r));
    // "a NAT rule" and "the kernel" say nothing next to the real reason; the web server is the panel's or the node's
    for w in v.values_mut() {
        for (vague, clear) in [
            ("nat", &[][..]),
            ("kernel", &[][..]),
            (
                "web",
                &["panel", "node", "cdn", "subdomain", "subsrv", "acme"][..],
            ),
        ] {
            let better = if clear.is_empty() {
                w.len() > 1
            } else {
                clear.iter().any(|c| w.contains(*c))
            };
            if better {
                w.remove(vague);
            }
        }
    }
    v
}

/// kanki-tunnel's firewall state on this machine (read only): `{"want": ["443/tcp", …], "opened": […]}`
pub(super) const TUNNEL_STATE: &str = "/var/lib/kanki-tunnel/fw.json";

/// The rules kanki-tunnel's agent here wants open (none when it is not installed)
pub(super) fn tunnel_wants() -> BTreeSet<String> {
    let text = match std::fs::read_to_string(TUNNEL_STATE) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return BTreeSet::new(),
        Err(e) => {
            eprintln!("firewall: {}: {}", TUNNEL_STATE, e);
            return BTreeSet::new();
        }
    };
    tunnel_wants_of(&text)
}

pub(super) fn tunnel_wants_of(text: &str) -> BTreeSet<String> {
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(v) => v["want"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r.as_str())
            .filter(|r| valid_rule(r))
            .map(String::from)
            .collect(),
        Err(e) => {
            eprintln!("firewall: {} is damaged: {}", TUNNEL_STATE, e);
            BTreeSet::new()
        }
    }
}

/// the rules ufw has, on or off ("ufw show added" lists them either way)
pub(super) fn added_rules() -> BTreeSet<String> {
    let (ok, out) = ufw(&["show", "added"]);
    if !ok {
        eprintln!(
            "firewall: ufw show added failed: {}",
            crate::sys::last_line(&out)
        );
        return BTreeSet::new();
    }
    out.lines()
        .filter_map(|l| l.trim().strip_prefix("ufw allow "))
        .map(|r| r.trim().to_string())
        .filter(|r| valid_rule(r))
        .collect()
}
