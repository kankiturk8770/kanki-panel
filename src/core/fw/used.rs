//! Which open ports something uses, and what
use super::*;
use crate::util::SharedLock;

/// Does anything use the open rule `r`: a rule of `need` inside it, or a program that listens there (`live`)
pub(super) fn used(r: &str, need: &[(u16, u16, bool)], live: &HashSet<(u16, bool)>) -> bool {
    let Some((a, b, udp)) = span(r) else {
        return true;
    };
    need.iter().any(|n| n.2 == udp && n.0 <= b && a <= n.1)
        || live.iter().any(|(p, u)| *u == udp && (a..=b).contains(p))
}

/// A listening port: (port, udp, program, unit)
pub(super) type Listener = (u16, bool, String, String);

/// Is this socket a user's flow through one of Kanki's programs, and not a service?
fn flow((p, udp, prog, unit): &Listener) -> bool {
    *udp && OUTGOING.contains(p) && (prog == "kernel" || ours(prog, unit))
}

/// The open rules nothing uses, from `ufw status`: no owner, no core, no program, not SSH and none of `tunnels` (what
/// kanki-tunnel's agent wants; while nobody knows that, any rule may be one of its own, and this is not to be asked)
pub(super) fn unused_with(status: &str, st: &State, tunnels: &BTreeSet<String>) -> Vec<String> {
    let (listeners, hidden) = (crate::certbot::public_listeners(), hidden_users(""));
    let mut need: Vec<(u16, u16, bool)> = labeled_with(st, tunnels, &listeners, &hidden)
        .keys()
        .chain(&hidden)
        .filter_map(|r| span(r))
        .collect();
    need.extend(ssh_ports().iter().map(|p| (*p, *p, false)));
    // a user's UDP flow through Xray or Hysteria2 must not keep a left-over rule open
    let live = listeners
        .iter()
        .filter(|l| !flow(l))
        .map(|l| (l.0, l.1))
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

/// The UDP ports (first, last) something on this server answers on, for who wants to lead a whole range of ports elsewhere
/// (Hysteria2's hopping, whose own NAT chain is `chain`): what programs listen on, WireGuard interfaces and NAT rules, the
/// tunnels' too, the cores' configs and every port that is wanted here. A core or a tunnel that is not up yet keeps its port.
pub fn udp_in_use(chain: &str) -> Vec<(u16, u16)> {
    let (listeners, hidden) = (crate::certbot::public_listeners(), hidden_users(chain));
    // which of them the tunnels want is said by their state; without it every socket counts, also one that may be a flow.
    // Nothing is closed on its account: it is read without the tunnel's lock, or the ports to hop over would change for a
    // moment whenever the tunnel's agent works on its own
    let tunnels = tunnel_ports(TUNNEL_STATE);
    let sure = tunnels.is_some();
    let live = listeners
        .iter()
        .filter(|l| l.1 && !(sure && flow(l)))
        .map(|l| (l.0, l.0));
    labeled_with(&load(), &tunnels.unwrap_or_default(), &listeners, &hidden)
        .keys()
        .chain(&hidden)
        .filter_map(|r| span(r))
        .filter(|s| s.2)
        .map(|s| (s.0, s.1))
        .chain(live)
        .collect()
}

/// The rules for the ports of one `iptables -t nat -S` listing: what leads somewhere else (`--dport`, `--dports`) and where
/// to (`--to-ports`), ranges as ranges. The chain `except` is left out
pub(super) fn nat_ports(list: &str, except: &str) -> BTreeSet<String> {
    let mut v = BTreeSet::new();
    for l in list.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.get(1).is_some_and(|c| *c == except) {
            continue;
        }
        let proto = f
            .windows(2)
            .find(|w| w[0] == "-p")
            .map(|w| w[1])
            .unwrap_or("");
        for w in f
            .windows(3)
            .filter(|w| w[0] != "!" && ["--dport", "--dports", "--to-ports"].contains(&w[1]))
        {
            for ports in w[2].split(',') {
                let (a, b) = ports.split_once([':', '-']).unwrap_or((ports, ports));
                let ports = if a == b {
                    a.to_string()
                } else {
                    format!("{}:{}", a, b)
                };
                v.extend(
                    ["tcp", "udp"]
                        .iter()
                        .filter(|pr| proto.is_empty() || proto == **pr)
                        .map(|pr| format!("{}/{}", ports, pr))
                        .filter(|r| valid_rule(r)),
                );
            }
        }
    }
    v
}

/// ports that a kernel module or iptables uses without a listening socket (WireGuard / AmneziaWG
/// interfaces, NAT redirects but those of the chain `except`, Docker): never offered for closing
pub(super) fn hidden_users(except: &str) -> BTreeSet<String> {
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
    v.extend(nat_ports(&nat, except));
    v
}

/// programs of Kanki (and the services it installs) whose listening ports the guard keeps open
pub(super) const OURS: &[&str] = &[
    "kanki-panel",
    "kanki-tunnel",
    "caddy",
    "hysteria",
    "xray",
    "sshd",
];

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
/// kanki.env, what Kanki's programs listen on from outside, NAT redirects, every owner's rules and `tunnels`.
pub(super) fn needed_with(st: &State, tunnels: &BTreeSet<String>) -> BTreeSet<String> {
    labeled(st, tunnels).into_keys().collect()
}

/// `needed_with`, each rule with what it is for (the panel's firewall table, 3.62.0): "ssh", "wg", "awg", "hy2",
/// "panel", "node", an owner ("tunnels", "dns", "xray" …) or the program that listens there
pub(super) fn labeled(
    st: &State,
    tunnels: &BTreeSet<String>,
) -> BTreeMap<String, BTreeSet<String>> {
    labeled_with(
        st,
        tunnels,
        &crate::certbot::public_listeners(),
        &hidden_users(""),
    )
}

/// `tunnels`: the ports kanki-tunnel's agent wants, read once by who asks. Read here again, they could be unknown the
/// second time (its agent is at work) and would count as needed by nobody
pub(super) fn labeled_with(
    st: &State,
    tunnels: &BTreeSet<String>,
    listeners: &[Listener],
    hidden: &BTreeSet<String>,
) -> BTreeMap<String, BTreeSet<String>> {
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
    for (port, udp, prog, unit) in listeners {
        // UDP in the range of outgoing sockets is a user's flow, not a service, also when its socket was closed before its
        // program could be read (it looks like the kernel's then): real services there are named by a config, the
        // kernel's own list (`hidden_users`) or an owner
        if (*udp && OUTGOING.contains(port)) || !(ours(prog, unit) || (*udp && prog == "kernel")) {
            continue;
        }
        add(rule(*port, *udp), &reason(prog, unit));
    }
    // a range that NAT leads elsewhere is in use, but ufw never sees its packets (it sees the port they go to): opening it
    // would only show whatever else listens in there
    for r in hidden.iter().filter(|r| !r.contains(':')) {
        add(r.clone(), "nat");
    }
    // 4.0: the ports kanki-tunnel's agent on this machine needs (its own `want` list)
    for r in tunnels {
        add(r.clone(), "tunnel");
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

/// The rules kanki-tunnel's agent here wants open (an empty set when it is not installed), and its lock: until that is
/// dropped the agent changes none of them. None: nobody knows them now (its state is being changed, or neither it nor the
/// copy beside it reads), so no port may be closed on its account.
pub(super) fn tunnel_wants() -> Option<(BTreeSet<String>, Option<SharedLock>)> {
    tunnel_wants_at(TUNNEL_STATE)
}

pub(super) fn tunnel_wants_at(path: &str) -> Option<(BTreeSet<String>, Option<SharedLock>)> {
    let lock = match SharedLock::try_take(&format!("{}.lock", path)) {
        Ok(l) => l,
        // the agent is at work on them: over in a moment, and asked again soon
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return None,
        Err(e) => {
            tell(format!("{}.lock: {}", path, e));
            return None;
        }
    };
    Some((tunnel_ports(path)?, lock))
}

/// A trouble that is looked for several times a minute: each is told once
pub(super) struct Told(Mutex<String>);

impl Told {
    pub(super) const fn new() -> Told {
        Told(Mutex::new(String::new()))
    }

    /// What is wrong now ("" = nothing)
    pub(super) fn tell(&self, now: String) {
        let mut said = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if *said != now {
            if !now.is_empty() {
                eprintln!("firewall: {}", now);
            }
            *said = now;
        }
    }
}

/// A trouble with the tunnels' state ("" = none)
fn tell(now: String) {
    static SAID: Told = Told::new();
    SAID.tell(now);
}

/// The rules of `tunnel_wants` without the lock, for who only looks (the file is replaced whole: it never reads half)
pub(super) fn tunnel_ports(path: &str) -> Option<BTreeSet<String>> {
    let read = |path: &str| match std::fs::read_to_string(path) {
        Ok(t) => tunnel_wants_of(&t).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    };
    let e = match read(path) {
        Ok(w) => {
            tell(String::new());
            return Some(w.unwrap_or_default());
        }
        Err(e) => format!("{} does not read ({})", path, e),
    };
    match read(&format!("{}.bak", path)) {
        Ok(Some(w)) => {
            tell(format!("{}, using the last good copy", e));
            Some(w)
        }
        _ => {
            tell(format!(
                "{} and has no good copy: no port is closed until the tunnels' ports are known again",
                e
            ));
            None
        }
    }
}

pub(super) fn tunnel_wants_of(text: &str) -> Result<BTreeSet<String>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    Ok(v["want"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str())
        .filter(|r| valid_rule(r))
        .map(String::from)
        .collect())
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
