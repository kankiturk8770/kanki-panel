//! The services of a server: their ports, their state, a restart, their removal
use super::*;

pub const SERVICES: &[(&str, &str)] = &[
    ("wireguard", "wg-quick@wg0"),
    ("amneziawg", "awg-quick@awg0"),
    ("hysteria2", "hysteria-server"),
    ("web", "caddy"),
    ("panel", "kanki-panel"),
    ("node", "kanki-node"),
];

/// Whose lines the logs page shows besides those (they are run from pages of their own)
pub(super) const LOGGED: &[(&str, &str)] = &[
    ("xray", "kanki-xray"),
    ("tunnel", "kanki-tunnel"),
    ("tunnel", "kanki-tunnel-agent"),
];

/// `systemctl disable --now` for a unit that may not be installed
pub(super) fn unit_off(unit: &str) {
    crate::sys::logged("remove", "systemctl", &["disable", "--now", "-q", unit], 60);
}

/// A unit file Kanki wrote, disabled and deleted
pub(super) fn unit_gone(unit: &str) {
    let f = format!("/etc/systemd/system/{}.service", unit);
    if std::path::Path::new(&f).exists() {
        unit_off(unit);
    }
    crate::sys::remove(std::path::Path::new(&f));
}

/// Only services that are installed (enabled or active)
pub fn service_states() -> Value {
    let v: Vec<Value> = SERVICES
        .iter()
        .filter_map(|(k, unit)| {
            let enabled = sh("systemctl", &["is-enabled", *unit]);
            let st = sh("systemctl", &["is-active", *unit]);
            if enabled != "enabled" && st != "active" {
                return None;
            }
            Some(json!({"key": k, "unit": unit, "active": st == "active", "state": st}))
        })
        .collect();
    json!(v)
}

pub(super) fn set_line(path: &str, prefix: &str, new: &str) -> Result<(), String> {
    let t = std::fs::read_to_string(path).map_err(|e| format!("{}: {}", path, e))?;
    let mut hit = false;
    let out: Vec<String> = t
        .lines()
        .map(|l| {
            if !hit && l.starts_with(prefix) {
                hit = true;
                new.to_string()
            } else {
                l.to_string()
            }
        })
        .collect();
    if !hit {
        return Err(format!("{} has no {} line", path, prefix));
    }
    // these files hold private keys: written whole (no half file on a crash), owner only, owner kept
    crate::util::write_private(path, &(out.join("\n") + "\n"))
        .map_err(|e| format!("{}: {}", path, e))
}

/// The port of `key = 51820` (a trailing `# comment` is not part of it)
pub(super) fn conf_port(path: &str, key: &str) -> Option<u16> {
    port_of_line(&read(path), key)
}

pub(super) fn port_of_line(text: &str, key: &str) -> Option<u16> {
    let l = text.lines().find(|l| l.trim_start().starts_with(key))?;
    let v = l.split_once('=')?.1;
    v.split('#').next()?.trim().trim_matches('"').parse().ok()
}

pub(super) fn parse_port(v: &Value) -> Result<Option<u16>, String> {
    let s = match v {
        Value::String(x) => x.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    if s.is_empty() {
        return Ok(None);
    }
    match s.parse::<u16>() {
        Ok(p) if p >= 1 => Ok(Some(p)),
        _ => Err(format!("invalid port {}", s)),
    }
}

/// Moves a WireGuard / AmneziaWG interface to `port` and checks that it listens there; when it does not, the
/// config goes back to `old` and the interface is brought back up on it, so a failed change leaves the users on
/// the port their configs point at
pub(super) fn apply_wg(
    tool: &str,
    iface: &str,
    conf: &str,
    unit: &str,
    port: u16,
    old: u16,
) -> Result<(), String> {
    set_line(conf, "ListenPort", &format!("ListenPort = {}", port))?;
    let moved = (|| {
        // change it live so the connected users are not dropped; fall back to a restart
        if !crate::sys::run(tool, &["set", iface, "listen-port", &port.to_string()], 15).0 {
            let (ok, out) = crate::sys::run("systemctl", &["restart", unit], 60);
            if !ok {
                return Err(format!(
                    "systemctl restart {}: {}",
                    unit,
                    crate::sys::last_line(&out)
                ));
            }
        }
        let (ok, out) = crate::sys::run(tool, &["show", iface, "listen-port"], 15);
        match out.trim().parse::<u16>() {
            Ok(p) if ok && p == port => Ok(()),
            _ => Err(format!(
                "{} does not listen on {} after the change",
                iface, port
            )),
        }
    })();
    let Err(e) = moved else { return Ok(()) };
    let back = set_line(conf, "ListenPort", &format!("ListenPort = {}", old)).and_then(|()| {
        let (ok, out) = crate::sys::run("systemctl", &["restart", unit], 60);
        if ok {
            Ok(())
        } else {
            Err(format!(
                "systemctl restart {}: {}",
                unit,
                crate::sys::last_line(&out)
            ))
        }
    });
    Err(match back {
        Ok(()) => format!("{} (port {} kept)", e, old),
        Err(b) => format!("{}; putting back port {} failed too: {}", e, old, b),
    })
}

/// Moves Hysteria2 to `port` and checks that it stays up there; otherwise both files go back to `old` and it is
/// restarted on it
pub(super) fn apply_hy2(hyc: &str, envf: &str, port: u16, old: u16) -> Result<(), String> {
    let put = |p: u16| -> Result<(), String> {
        set_line(hyc, "listen:", &format!("listen: :{}", p))?;
        set_line(envf, "HY2_PORT=", &format!("HY2_PORT={}", p))
    };
    let up = || -> Result<(), String> {
        let (ok, out) = crate::sys::run("systemctl", &["restart", "hysteria-server"], 60);
        if !ok {
            return Err(format!(
                "systemctl restart hysteria-server: {}",
                crate::sys::last_line(&out)
            ));
        }
        // a bad config makes it exit a moment after a successful start
        std::thread::sleep(std::time::Duration::from_secs(2));
        if !crate::sys::run(
            "systemctl",
            &["is-active", "--quiet", "hysteria-server"],
            15,
        )
        .0
        {
            return Err("hysteria-server stopped after the restart".into());
        }
        Ok(())
    };
    let Err(e) = put(port).and_then(|()| up()) else {
        return Ok(());
    };
    Err(match put(old).and_then(|()| up()) {
        Ok(()) => format!("{} (port {} kept)", e, old),
        Err(b) => format!("{}; putting back port {} failed too: {}", e, old, b),
    })
}

/// Changes the WireGuard / AmneziaWG / Hysteria2 UDP ports of this server: edits the configs, applies
/// them, opens the firewall. Empty = keep. Body: {"wg": "", "awg": "", "hy2": ""}
pub fn set_ports(b: &Value) -> Value {
    const WGC: &str = "/etc/wireguard/wg0.conf";
    const AWGC: &str = "/etc/amnezia/amneziawg/awg0.conf";
    const HYC: &str = "/etc/hysteria/config.yaml";
    const ENVF: &str = "/etc/kanki/kanki.env";
    let (pw, pa, ph) = match (
        parse_port(&b["wg"]),
        parse_port(&b["awg"]),
        parse_port(&b["hy2"]),
    ) {
        (Ok(x), Ok(y), Ok(z)) => (x, y, z),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => return json!({"ok": false, "error": e}),
    };
    let reqs: [(&str, Option<u16>, Option<u16>); 3] = [
        ("wg", pw, conf_port(WGC, "ListenPort")),
        ("awg", pa, conf_port(AWGC, "ListenPort")),
        ("hy2", ph, conf_port(ENVF, "HY2_PORT")),
    ];
    let mut finals: Vec<u16> = vec![];
    for (_, n, c) in reqs.iter() {
        if let Some(p) = (*n).or(*c) {
            finals.push(p);
        }
    }
    let mut uniq = finals.clone();
    uniq.sort();
    uniq.dedup();
    if uniq.len() != finals.len() {
        return json!({"ok": false, "error": "the WireGuard, AmneziaWG and Hysteria2 ports must all be different"});
    }
    let mut done: Vec<String> = vec![];
    let mut errs: Vec<String> = vec![];
    // 3.85: per protocol asked for: {"ok": true} or {"ok": false, "error": ...} (the panel read the errors' first
    // words to know which port moved)
    let mut status = serde_json::Map::new();
    let mut fail = |status: &mut serde_json::Map<String, Value>, name: &str, e: String| {
        errs.push(format!("{}: {}", name, e));
        status.insert(name.to_string(), json!({ "ok": false, "error": e }));
    };
    let mut hy2_changed = false;
    for (name, new, cur) in reqs.iter() {
        let Some(p) = *new else { continue };
        if Some(p) == *cur {
            status.insert(name.to_string(), json!({ "ok": true }));
            continue;
        }
        let Some(old) = *cur else {
            fail(&mut status, name, "not installed on this server".into());
            continue;
        };
        if std::net::UdpSocket::bind(("0.0.0.0", p)).is_err() {
            fail(
                &mut status,
                name,
                format!("UDP port {} is already in use", p),
            );
            continue;
        }
        let r = match *name {
            "wg" => apply_wg("wg", "wg0", WGC, "wg-quick@wg0", p, old),
            "awg" => apply_wg("awg", "awg0", AWGC, "awg-quick@awg0", p, old),
            _ => apply_hy2(HYC, ENVF, p, old),
        };
        match r {
            Ok(()) => {
                done.push(format!("{} -> {}", name, p));
                status.insert(name.to_string(), json!({ "ok": true }));
                if *name == "hy2" {
                    hy2_changed = true;
                }
            }
            Err(e) => fail(&mut status, name, e),
        }
    }
    // the ports in use now are open, the ones they replaced are closed (unless something else uses them)
    let now: Vec<String> = [
        conf_port(WGC, "ListenPort"),
        conf_port(AWGC, "ListenPort"),
        conf_port(ENVF, "HY2_PORT"),
    ]
    .into_iter()
    .flatten()
    .map(|p| crate::fw::rule(p, true))
    .collect();
    crate::fw::sync("vpn", now);
    if hy2_changed {
        // the panel / node reads HY2_PORT at start: restart it a moment after this answer is sent
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(2));
            for unit in ["kanki-panel", "kanki-node"] {
                if std::path::Path::new(&format!("/etc/systemd/system/{}.service", unit)).exists() {
                    crate::sys::logged("ports", "systemctl", &["restart", unit], 60);
                }
            }
        });
    }
    json!({"ok": errs.is_empty(), "changed": done, "errors": errs, "status": status})
}

/// This node was deleted in the panel: its VPN part goes (`strip_vpn`) and the node agent, this process, stops itself
/// last. Runs a moment after the answer was sent (the answer goes through the web server in front). Blocking.
pub fn remove_node() {
    std::thread::sleep(std::time::Duration::from_secs(2));
    if !strip_vpn() {
        return;
    }
    crate::sys::logged("remove", "systemctl", &["stop", "kanki-node"], 60);
    std::process::exit(0);
}

/// Takes the VPN part off this server: WireGuard, AmneziaWG and Hysteria2 are stopped and turned off, their firewall
/// ports closed, the web server in front of the node agent goes when it serves nothing else, and so do the node agent
/// and its files. False: the main panel runs on this machine, its VPN is the panel's own and nothing is removed.
/// Blocking.
pub fn strip_vpn() -> bool {
    const WGC: &str = "/etc/wireguard/wg0.conf";
    const AWGC: &str = "/etc/amnezia/amneziawg/awg0.conf";
    const ENVF: &str = "/etc/kanki/kanki.env";
    if std::path::Path::new("/etc/systemd/system/kanki-panel.service").exists() {
        eprintln!("deleted in the panel, but the main panel runs here: VPN services are kept");
        return false;
    }
    let env = crate::util::load_env(ENVF);
    let mut close: Vec<String> = vec![];
    for p in [
        conf_port(WGC, "ListenPort"),
        conf_port(AWGC, "ListenPort"),
        conf_port(ENVF, "HY2_PORT"),
    ]
    .into_iter()
    .flatten()
    {
        close.push(crate::fw::rule(p, true));
    }
    for unit in ["wg-quick@wg0", "awg-quick@awg0", "hysteria-server"] {
        unit_off(unit);
    }
    // the web server in front of the node agent: only when its Caddyfile is the one the installer wrote
    let public = env
        .get("NODE_PUBLIC_PORT")
        .and_then(|p| p.trim().parse::<u16>().ok());
    if let Some(pp) = public {
        let ours = leftover::serves_only_node(&read(leftover::CADDYFILE), pp);
        if ours {
            leftover::web_server();
        }
        if ours || !crate::certbot::listening(pp, false) {
            close.push(crate::fw::rule(pp, false));
        }
    }
    for r in close.iter().filter(|r| crate::fw::valid_rule(r)) {
        crate::fw::delete_rule(r);
    }
    eprintln!("deleted in the panel: VPN services stopped, the node agent removes itself");
    leftover::kernel_rules();
    let domains = crate::domain::served().unwrap_or_else(|e| {
        eprintln!("wipe: its certificate stays: {}", e);
        vec![]
    });
    crate::sys::remove(std::path::Path::new(ENVF));
    wipe_vpn_files();
    // its certificate last: nothing on this server names the domain any more
    for d in &domains {
        crate::domain::let_go(d);
    }
    crate::certbot::keep_port80();
    // stopped by the caller when it is the node itself (`stop` would end this very process here)
    let own = std::env::args().nth(1).as_deref() == Some("node");
    let off: &[&str] = if own {
        &["disable", "-q", "kanki-node"]
    } else {
        &["disable", "--now", "-q", "kanki-node"]
    };
    crate::sys::logged("remove", "systemctl", off, 60);
    crate::sys::remove(std::path::Path::new(
        "/etc/systemd/system/kanki-node.service",
    ));
    crate::sys::logged("remove", "systemctl", &["daemon-reload"], 60);
    // the server agent of this machine (when it is still here) takes the rest when it goes
    wipe_all_if_last();
    true
}

/// The files of the VPN part a removed node leaves (its services are already off): WireGuard and
/// AmneziaWG configs, Hysteria2 whole (config, units, program), the node's certificate and settings. Blocking.
pub fn wipe_vpn_files() {
    for f in [
        "/etc/wireguard/wg0.conf",
        "/etc/amnezia/amneziawg/awg0.conf",
        crate::domain::TLS_HOOK,
        "/etc/kanki/kanki.env",
        "/etc/systemd/system/hysteria-server.service",
        "/etc/systemd/system/hysteria-server@.service",
        "/usr/local/bin/hysteria",
    ] {
        if let Err(e) = std::fs::remove_file(f) {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("wipe: {}: {}", f, e);
            }
        }
    }
    leftover::file_and_empty_dir("/etc/hysteria/config.yaml");
    leftover::file_and_empty_dir(crate::hy2::DROP_IN);
    leftover::user_gone("hysteria", "/var/lib/hysteria");
    // the runs that added single cores
    for (c, _, _) in crate::cores::CORES {
        crate::cores::setup_job(c).clear();
    }
    leftover::dir_gone(crate::domain::TLS_DIR);
    crate::sys::logged("wipe", "systemctl", &["daemon-reload"], 60);
}

/// When nothing of Kanki is left on this machine (no panel, no node, no server agent), the rest goes
/// too: /etc/kanki, /var/lib/kanki, the program, the `kanki` command, Xray and the units Kanki wrote.
/// Called by the node and by the agent as each removes itself, so the one that goes last cleans up.
/// Blocking.
pub fn wipe_all_if_last() {
    let unit =
        |u: &str| std::path::Path::new(&format!("/etc/systemd/system/{}.service", u)).exists();
    if unit("kanki-panel") || unit("kanki-node") || unit("kanki-tunnel") {
        return;
    }
    for u in ["kanki-xray", "kanki-gre"] {
        unit_gone(u);
    }
    wipe_tunnel_agent();
    for u in crate::HARDENED {
        leftover::file_and_empty_dir(&crate::hardening_file(u));
    }
    crate::sys::logged("wipe", "systemctl", &["daemon-reload"], 60);
    crate::certbot::forget_unused();
    leftover::cert_group_gone();
    match crate::util::exe_path() {
        Ok(exe) => crate::sys::remove(&exe),
        Err(e) => eprintln!("wipe: this program's path is unknown: {}", e),
    }
    for f in [
        "/usr/local/bin/kanki",
        "/usr/local/bin/kanki-panel",
        "/usr/local/bin/kanki-xray",
        "/etc/sysctl.d/90-kanki-tunnel.conf",
        crate::netq::CONF,
        crate::netq::JOURNAL_CONF,
        crate::certbot::DEPLOY_HOOK,
    ] {
        crate::sys::remove(std::path::Path::new(f));
    }
    for d in [
        "/etc/kanki",
        "/var/lib/kanki",
        "/usr/local/share/kanki-xray",
    ] {
        leftover::dir_gone(d);
    }
    eprintln!("nothing of Kanki is left on this server: its files are removed");
}

/// This server's kanki-tunnel agent: its tunnels are taken down (interfaces, forwards, the ports it opened) and its
/// service, settings and program go. Kept whole where the tunnel controller runs (the panel's own server).
pub(super) fn wipe_tunnel_agent() {
    const BIN: &str = "/usr/local/bin/kanki-tunnel";
    if std::path::Path::new("/etc/systemd/system/kanki-tunnel-controller.service").exists() {
        return;
    }
    unit_gone("kanki-tunnel-agent");
    if std::path::Path::new(BIN).exists() {
        crate::sys::logged("wipe", BIN, &["down"], 60);
    }
    for f in [
        BIN.to_string(),
        format!("{}.prev", BIN),
        format!("{}.rolled-back", BIN),
    ] {
        crate::sys::remove(std::path::Path::new(&f));
    }
    for d in ["/etc/kanki-tunnel", "/var/lib/kanki-tunnel"] {
        leftover::dir_gone(d);
    }
}

/// Runs the server agent (tunnels, Xray) next to this node, as the panel asked: the same
/// program file with `tunnel-agent`, its settings in /etc/kanki/tunnel.env. Blocking.
pub fn setup_tunnel_agent(
    panel: &str,
    id: &str,
    token: &str,
    insecure: bool,
) -> Result<(), String> {
    let word = |s: &str| {
        !s.is_empty()
            && s.len() <= 80
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    };
    if !word(id) || !word(token) {
        return Err("bad agent id or token".into());
    }
    let panel = panel.trim().trim_end_matches('/');
    if !panel.starts_with("https://")
        || panel.len() > 200
        || panel
            .bytes()
            .any(|c| c.is_ascii_whitespace() || c == b'\'' || c == b'"')
    {
        return Err("bad panel address".into());
    }
    let exe = crate::util::exe_path()
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .to_string();
    std::fs::create_dir_all("/etc/kanki").map_err(|e| format!("/etc/kanki: {}", e))?;
    std::fs::create_dir_all("/var/lib/kanki").map_err(|e| format!("/var/lib/kanki: {}", e))?;
    let envf = crate::agents::agent::ENV_FILE;
    // the agent's token: never readable by anyone else, not even for a moment
    crate::util::write_private(
        envf,
        &format!(
            "PANEL_URL={}\nAGENT_ID={}\nAGENT_TOKEN={}\nINSECURE={}\n",
            panel,
            id,
            token,
            if insecure { "1" } else { "" }
        ),
    )
    .map_err(|e| e.to_string())?;
    let unit = format!(
        "[Unit]\nDescription=Kanki (kanki-tunnel)\nAfter=network-online.target wg-quick@wg0.service\nStartLimitIntervalSec=0\n\n[Service]\nExecStart={} tunnel-agent\n{}\n[Install]\nWantedBy=multi-user.target\n",
        exe, SERVICE_RULES
    );
    crate::util::write_private("/etc/systemd/system/kanki-tunnel.service", &unit)
        .map_err(|e| e.to_string())?;
    for args in [
        &["daemon-reload"][..],
        &["enable", "-q", "kanki-tunnel"],
        &["restart", "kanki-tunnel"],
    ] {
        let (ok, out) = crate::sys::run("systemctl", args, 60);
        if !ok {
            return Err(format!(
                "systemctl {} failed: {}",
                args.join(" "),
                crate::sys::last_line(&out)
            ));
        }
    }
    Ok(())
}

pub fn repair_services() -> Value {
    let mut out = vec![];
    for (k, unit) in SERVICES
        .iter()
        .filter(|(k, _)| !["web", "panel", "node"].contains(k))
    {
        let unit: &str = unit;
        if sh("systemctl", &["is-enabled", unit]) != "enabled" {
            continue;
        }
        let ok = crate::sys::logged("repair", "systemctl", &["restart", unit], 90);
        out.push(json!({"key": k, "unit": unit, "restarted": ok, "state": sh("systemctl", &["is-active", unit])}));
    }
    json!({"ok": true, "services": out})
}

pub(super) async fn service_action(
    State(app): St,
    h: HeaderMap,
    Path((name, action)): Path<(String, String)>,
) -> Response {
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    } // 3.68: a login session only, never an API token
    let Some((_, unit)) = SERVICES.iter().find(|(k, _)| *k == name) else {
        return err(StatusCode::BAD_REQUEST, "unknown service");
    };
    let unit: &str = unit;
    if !["start", "stop", "restart"].contains(&action.as_str()) {
        return err(StatusCode::BAD_REQUEST, "unknown action");
    }
    if action == "restart" && unit == "kanki-panel" {
        restart_self();
        return Json(json!({"ok": true})).into_response();
    }
    // never saw off the branch the panel itself sits on: web / panel / node can only be restarted
    if action != "restart" && ["kanki-panel", "caddy", "kanki-node"].contains(&unit) {
        return err(
            StatusCode::BAD_REQUEST,
            "this service can only be restarted",
        );
    }
    let (ok, out) = crate::sys::run("systemctl", &[action.as_str(), unit], 90);
    if ok {
        Json(json!({"ok": true})).into_response()
    } else {
        Json(json!({"ok": false, "error": crate::sys::last_line(&out)})).into_response()
    }
}

/// The restart rules of Kanki's own services (install.sh, `unit_file`, writes the same)
pub(crate) const SERVICE_RULES: &str = "Restart=on-failure
# the program ends with 0 when it wants to be started again (an update, a restored backup)
RestartForceExitStatus=0
RestartSec=2
RestartSteps=6
RestartMaxDelaySec=60
LimitNOFILE=1048576
";

/// The panel starts again. The answer goes out first.
pub fn restart_self() {
    #[cfg(test)]
    RESTARTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    #[cfg(not(test))]
    tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        crate::util::restart_me()
    });
}

/// restarts asked for (tests: the process stays)
#[cfg(test)]
pub static RESTARTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
