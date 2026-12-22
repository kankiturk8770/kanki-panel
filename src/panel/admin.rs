//! Admin extras: system stats, services, bot management, bulk actions, self-update, repair
use crate::api::{err, user_json};
use crate::guard;
use crate::App;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;

type St = State<Arc<App>>;

pub const SERVICES: &[(&str, &str)] = &[
    ("wireguard", "wg-quick@wg0"),
    ("amneziawg", "awg-quick@awg0"),
    ("hysteria2", "hysteria-server"),
    ("web", "caddy"),
    ("panel", "kanki-panel"),
    ("node", "kanki-node"),
];

/// 3.71: the CPU cores of this machine: the `processor` lines of /proc/cpuinfo, else what the process may use
/// (some ARM kernels and containers list none), never 0
fn cpu_count() -> usize {
    let n = std::fs::read_to_string("/proc/cpuinfo")
        .map(|s| s.lines().filter(|l| l.starts_with("processor")).count())
        .unwrap_or(0);
    if n > 0 {
        n
    } else {
        std::thread::available_parallelism()
            .map(|x| x.get())
            .unwrap_or(1)
    }
}

/// What `cmd args...` printed (empty when it could not run; `systemctl is-active` exits non-zero for
/// "inactive", which is still the answer)
fn sh(cmd: &str, args: &[&str]) -> String {
    let (_, out) = crate::sys::run(cmd, args, 20);
    out.trim().to_string()
}

/// `systemctl disable --now` for a unit that may not be installed
fn unit_off(unit: &str) {
    crate::sys::logged("remove", "systemctl", &["disable", "--now", "-q", unit], 60);
}

/// A unit file Kanki wrote, disabled and deleted
fn unit_gone(unit: &str) {
    let f = format!("/etc/systemd/system/{}.service", unit);
    if std::path::Path::new(&f).exists() {
        unit_off(unit);
    }
    crate::sys::remove(std::path::Path::new(&f));
}

fn read(p: &str) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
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

// ------------------------------------------------------------ change the VPN ports of this server

fn set_line(path: &str, prefix: &str, new: &str) -> Result<(), String> {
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
fn conf_port(path: &str, key: &str) -> Option<u16> {
    port_of_line(&read(path), key)
}

fn port_of_line(text: &str, key: &str) -> Option<u16> {
    let l = text.lines().find(|l| l.trim_start().starts_with(key))?;
    let v = l.split_once('=')?.1;
    v.split('#').next()?.trim().trim_matches('"').parse().ok()
}

fn parse_port(v: &Value) -> Result<Option<u16>, String> {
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
fn apply_wg(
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
fn apply_hy2(hyc: &str, envf: &str, port: u16, old: u16) -> Result<(), String> {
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
        let cf = std::fs::read_to_string("/etc/caddy/Caddyfile").unwrap_or_default();
        let ours =
            cf.contains(&format!("https://:{} {{", pp)) && cf.matches("reverse_proxy").count() == 1;
        if ours {
            unit_off("caddy");
        }
        if ours || !crate::certbot::listening(pp, false) {
            close.push(crate::fw::rule(pp, false));
        }
    }
    for r in close.iter().filter(|r| crate::fw::valid_rule(r)) {
        crate::fw::delete_rule(r);
    }
    eprintln!("deleted in the panel: VPN services stopped, the node agent removes itself");
    crate::sys::remove(std::path::Path::new(ENVF));
    wipe_vpn_files();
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
        "/etc/hysteria/config.yaml",
        "/etc/letsencrypt/renewal-hooks/deploy/kanki.sh",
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
    // the runs that added single cores
    for (c, _, _) in crate::cores::CORES {
        crate::cores::setup_job(c).clear();
    }
    if let Err(e) = std::fs::remove_dir_all("/etc/kanki/tls") {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("wipe: /etc/kanki/tls: {}", e);
        }
    }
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
    crate::sys::logged("wipe", "systemctl", &["daemon-reload"], 60);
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
    ] {
        crate::sys::remove(std::path::Path::new(f));
    }
    for d in [
        "/etc/kanki",
        "/var/lib/kanki",
        "/usr/local/share/kanki-xray",
    ] {
        if let Err(e) = std::fs::remove_dir_all(d) {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("wipe: {}: {}", d, e);
            }
        }
    }
    eprintln!("nothing of Kanki is left on this server: its files are removed");
}

/// This server's kanki-tunnel agent: its tunnels are taken down (interfaces, forwards, the ports it opened) and its
/// service, settings and program go. Kept whole where the tunnel controller runs (the panel's own server).
fn wipe_tunnel_agent() {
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
        if let Err(e) = std::fs::remove_dir_all(d) {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("wipe: {}: {}", d, e);
            }
        }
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
        "[Unit]\nDescription=Kanki (kanki-tunnel)\nAfter=network-online.target wg-quick@wg0.service\n\n[Service]\nExecStart={} tunnel-agent\nRestart=always\nRestartSec=3\nLimitNOFILE=65535\n\n[Install]\nWantedBy=multi-user.target\n",
        exe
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

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/api/system", get(system))
        .route("/api/live", get(live))
        .route("/api/logs", get(logs))
        .route("/api/services/:name/:action", post(service_action))
        .route("/api/bot", get(bot_get).put(bot_put).delete(bot_delete))
        .route("/api/bot/test", post(bot_test))
        .route("/api/bot/pause", post(bot_pause))
        .route("/api/bulk/users", post(bulk))
        .route("/api/update/check", get(update_check))
        .route("/api/update/apply", post(update_apply))
        .route("/api/qr", get(qr))
}

/// The longest text the admin QR endpoint takes
const QR_MAX: usize = 2048;

async fn qr(State(app): St, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    guard!(app, h, "users:read");
    let text = q.get("text").cloned().unwrap_or_default();
    // 3.68: a QR code holds at most ~2.9 KB; longer input is refused before any work
    if text.is_empty() || text.len() > QR_MAX {
        return err(StatusCode::BAD_REQUEST, "text: 1 to 2048 bytes");
    }
    match crate::util::qr_svg(&text) {
        Some(svg) => ([(axum::http::header::CONTENT_TYPE, "image/svg+xml")], svg).into_response(),
        None => err(StatusCode::BAD_REQUEST, "too large"),
    }
}

/// CPU, memory, disk and connections of this server, sent with the node info so the panel can judge its health
pub fn node_stats() -> Value {
    let load: Vec<f64> = read("/proc/loadavg")
        .split_whitespace()
        .take(3)
        .filter_map(|x| x.parse().ok())
        .collect();
    let cores = cpu_count();
    let (mut mt, mut ma, mut swt, mut swf) = (0f64, 0f64, 0f64, 0f64);
    for l in read("/proc/meminfo").lines() {
        let v: f64 = l
            .split_whitespace()
            .nth(1)
            .and_then(|x| x.parse().ok())
            .unwrap_or(0.0);
        if l.starts_with("MemTotal:") {
            mt = v;
        }
        if l.starts_with("MemAvailable:") {
            ma = v;
        }
        if l.starts_with("SwapTotal:") {
            swt = v;
        }
        if l.starts_with("SwapFree:") {
            swf = v;
        }
    }
    let df: Vec<String> = sh("df", &["-B1", "--output=size,used", "/"])
        .lines()
        .nth(1)
        .unwrap_or("")
        .split_whitespace()
        .map(|s| s.to_string())
        .collect();
    let (dt, du): (f64, f64) = (
        df.first().and_then(|x| x.parse().ok()).unwrap_or(0.0),
        df.get(1).and_then(|x| x.parse().ok()).unwrap_or(0.0),
    );
    let up: f64 = read("/proc/uptime")
        .split_whitespace()
        .next()
        .and_then(|x| x.parse().ok())
        .unwrap_or(0.0);
    json!({
        "cores": cores, "load": load,
        "cpu": ((load.first().copied().unwrap_or(0.0) / cores as f64) * 100.0).min(100.0).round(),
        "mem_total": mt * 1024.0, "mem_used": (mt - ma) * 1024.0,
        "swap_total": swt * 1024.0, "swap_used": (swt - swf) * 1024.0,
        "disk_total": dt, "disk_used": du, "uptime": up,
        "tcp": count_socks("/proc/net/tcp", "01") + count_socks("/proc/net/tcp6", "01"),
        "udp": count_socks("/proc/net/udp", "") + count_socks("/proc/net/udp6", ""),
        // the byte counters of the network card, for the traffic table of the servers (3.45.0)
        "net": nic_sample(),
        "os": crate::agents::upkeep::report(),
    })
}

/// The real network card of this machine and its byte counters since boot: {if, rx, tx, boot}.
/// Everything this server moves goes through it (VPN users, tunnels in and out, the panel), so the
/// panel turns two of these into what the server really used (`srvtraffic`). `boot` tells a reboot
/// (the counters start again from 0) from a counter that only went back by mistake.
pub fn nic_sample() -> Value {
    let n = crate::nic::read();
    json!({ "if": n.name, "rx": n.rx, "tx": n.tx, "clean": n.clean, "boot": read("/proc/sys/kernel/random/boot_id").trim() })
}

async fn system(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "admin");
    // systemctl for every service, df and ip: off the async workers (the dashboard asks often)
    match tokio::task::spawn_blocking(system_info).await {
        Ok(v) => Json(v).into_response(),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "system info failed"),
    }
}

fn system_info() -> Value {
    let load: Vec<f64> = read("/proc/loadavg")
        .split_whitespace()
        .take(3)
        .filter_map(|x| x.parse().ok())
        .collect();
    let cpus = cpu_count();
    let mut mt = 0f64;
    let mut ma = 0f64;
    for l in read("/proc/meminfo").lines() {
        let v: f64 = l
            .split_whitespace()
            .nth(1)
            .and_then(|x| x.parse().ok())
            .unwrap_or(0.0);
        if l.starts_with("MemTotal:") {
            mt = v;
        }
        if l.starts_with("MemAvailable:") {
            ma = v;
        }
    }
    let df: Vec<String> = sh("df", &["-B1", "--output=size,used", "/"])
        .lines()
        .nth(1)
        .unwrap_or("")
        .split_whitespace()
        .map(|s| s.to_string())
        .collect();
    let (dt, du): (f64, f64) = (
        df.first().and_then(|x| x.parse().ok()).unwrap_or(0.0),
        df.get(1).and_then(|x| x.parse().ok()).unwrap_or(0.0),
    );
    let up: f64 = read("/proc/uptime")
        .split_whitespace()
        .next()
        .and_then(|x| x.parse().ok())
        .unwrap_or(0.0);
    let nic = crate::nic::read();
    json!({
        "cpu": ((load.first().copied().unwrap_or(0.0) / cpus as f64) * 100.0).min(100.0).round(),
        "load": load, "cores": cpus,
        "mem_total": mt * 1024.0, "mem_used": (mt - ma) * 1024.0,
        "disk_total": dt, "disk_used": du, "uptime": up,
        "net_rx": nic.rx, "net_tx": nic.tx, "iface": nic.name,
        "services": service_states(), "version": crate::VERSION,
    })
}

async fn service_action(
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

/// systemd (Restart=always) brings the process back. The answer goes out first.
pub fn restart_self() {
    #[cfg(test)]
    RESTARTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    #[cfg(not(test))]
    tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        std::process::exit(0)
    });
}

/// restarts asked for (tests: the process stays)
#[cfg(test)]
pub static RESTARTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

// ---------------------------------------------------------------- live metrics (the dashboard polls this every few seconds)
/// Sockets listed in /proc/net/{tcp,udp}[6]. `state` is the hex TCP state ("01" established, "0A" listening); empty = all
fn count_socks(path: &str, state: &str) -> i64 {
    read(path)
        .lines()
        .skip(1)
        .filter(|l| state.is_empty() || l.split_whitespace().nth(3) == Some(state))
        .count() as i64
}

async fn live(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "admin");
    // cumulative CPU jiffies: the browser turns two samples into a real CPU percentage
    let stat = read("/proc/stat");
    let cf: Vec<f64> = stat
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .skip(1)
        .filter_map(|x| x.parse().ok())
        .collect();
    let cpu_total: f64 = cf.iter().take(8).sum();
    let cpu_idle: f64 = cf.get(3).copied().unwrap_or(0.0) + cf.get(4).copied().unwrap_or(0.0);
    let load: Vec<f64> = read("/proc/loadavg")
        .split_whitespace()
        .take(3)
        .filter_map(|x| x.parse().ok())
        .collect();
    let cores = cpu_count();
    let (mut mt, mut ma, mut swt, mut swf) = (0f64, 0f64, 0f64, 0f64);
    for l in read("/proc/meminfo").lines() {
        let v: f64 = l
            .split_whitespace()
            .nth(1)
            .and_then(|x| x.parse().ok())
            .unwrap_or(0.0);
        if l.starts_with("MemTotal:") {
            mt = v;
        }
        if l.starts_with("MemAvailable:") {
            ma = v;
        }
        if l.starts_with("SwapTotal:") {
            swt = v;
        }
        if l.starts_with("SwapFree:") {
            swf = v;
        }
    }
    let nic = crate::nic::read();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let up: f64 = read("/proc/uptime")
        .split_whitespace()
        .next()
        .and_then(|x| x.parse().ok())
        .unwrap_or(0.0);
    let host = read("/proc/sys/kernel/hostname").trim().to_string();
    let kernel = read("/proc/sys/kernel/osrelease").trim().to_string();
    let tcp_est = count_socks("/proc/net/tcp", "01") + count_socks("/proc/net/tcp6", "01");
    let tcp_listen = count_socks("/proc/net/tcp", "0A") + count_socks("/proc/net/tcp6", "0A");
    let udp = count_socks("/proc/net/udp", "") + count_socks("/proc/net/udp6", "");
    Json(json!({
        "ts": ts, "uptime": up, "cores": cores, "load": load, "host": host, "kernel": kernel,
        "cpu_total": cpu_total, "cpu_idle": cpu_idle,
        "mem_total": mt * 1024.0, "mem_used": (mt - ma) * 1024.0,
        "swap_total": swt * 1024.0, "swap_used": (swt - swf) * 1024.0,
        "iface": nic.name, "net_rx": nic.rx, "net_tx": nic.tx,
        "tcp_est": tcp_est, "tcp_listen": tcp_listen, "udp": udp,
    }))
    .into_response()
}

// ---------------------------------------------------------------- live logs (journald) for the dashboard
/// `src` is a key of SERVICES or "all"; returns the newest `n` lines, oldest first
async fn logs(State(app): St, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    guard!(app, h, "admin");
    let src = q.get("src").cloned().unwrap_or_else(|| "all".to_string());
    let n: usize = q.get("n").and_then(|x| x.parse().ok()).unwrap_or(300);
    let n = n.clamp(20, 2000);
    let units: Vec<&str> = if src == "all" {
        SERVICES.iter().map(|(_, u)| *u).collect()
    } else {
        match SERVICES.iter().find(|(k, _)| *k == src) {
            Some((_, u)) => vec![*u],
            None => return err(StatusCode::BAD_REQUEST, "unknown source"),
        }
    };
    // another server: the warnings and errors its agent reported (3.58.1)
    if let Some(sid) = q
        .get("server")
        .filter(|x| !x.is_empty() && x.as_str() != "local")
    {
        let mut lines = crate::agents::agent_log_lines(sid);
        if let Some(a) = lines.as_array_mut() {
            redact_lines(&app, a);
        }
        return Json(json!({ "src": src, "server": sid, "lines": lines })).into_response();
    }
    let units: Vec<String> = units.iter().map(|u| u.to_string()).collect();
    let mut lines = tokio::task::spawn_blocking(move || journal(&units, n, false))
        .await
        .unwrap_or_default();
    mark_restart_noise(
        &mut lines,
        app.env.get("PANEL_PORT").map(|s| s.trim()).unwrap_or(""),
    );
    redact_lines(&app, &mut lines);
    Json(json!({ "src": src, "lines": lines })).into_response()
}

/// 3.77.1: Caddy's «connection refused» to the panel's own port (and «aborting with incomplete response») in the
/// seconds the panel restarts (an update, a restart from the panel): not a fault. Such a line is kept in the log but
/// marked `restart` and lowered to info, so the dashboard never counts it as an error. A refusal far from any
/// restart of the panel stays an error (the panel really is down).
pub fn mark_restart_noise(lines: &mut [Value], panel_port: &str) {
    let restarts: Vec<i64> = lines
        .iter()
        .filter(|l| {
            let m = l["m"].as_str().unwrap_or("");
            m.contains("kanki-panel.service")
                && [
                    "Stopping",
                    "Stopped",
                    "Deactivated",
                    "Started",
                    "Scheduled restart",
                ]
                .iter()
                .any(|k| m.contains(k))
        })
        .filter_map(|l| l["ts"].as_i64())
        .collect();
    if restarts.is_empty() {
        return;
    }
    let own = if panel_port.is_empty() {
        String::new()
    } else {
        format!("127.0.0.1:{}", panel_port)
    };
    for l in lines.iter_mut() {
        if !l["u"].as_str().unwrap_or("").starts_with("caddy") {
            continue;
        }
        let m = l["m"].as_str().unwrap_or("");
        let refused =
            m.contains("connect: connection refused") && (own.is_empty() || m.contains(&own));
        if !(refused || m.contains("aborting with incomplete response")) {
            continue;
        }
        let ts = l["ts"].as_i64().unwrap_or(0);
        if restarts.iter().any(|r| ts >= r - 15 && ts <= r + 60) {
            l["p"] = json!(6);
            l["restart"] = json!(true);
        }
    }
}

/// The panel's own secrets (settings, env): never shown in a log line, whatever printed them
pub fn known_secrets(app: &App) -> Vec<String> {
    let mut v: Vec<String> = SECRET_SETTINGS
        .iter()
        .map(|k| app.db.get(k))
        .filter(|s| s.trim().len() >= 8)
        .collect();
    for k in ["NODE_TOKEN", "HY2_SECRET", "HY2_OBFS", "KANKI_MASTER_KEY"] {
        if let Some(x) = app.env.get(k).filter(|x| x.trim().len() >= 8) {
            v.push(x.trim().to_string());
        }
    }
    // the VPN servers' shared tokens
    v.extend(
        app.db
            .nodes()
            .into_iter()
            .map(|n| n.token)
            .filter(|t| t.trim().len() >= 8),
    );
    v
}

/// The settings that hold secrets (masked in logs and answers, sealed at rest)
pub const SECRET_SETTINGS: &[&str] = &[
    "totp_secret",
    "totp_pending",
    "sub_link_key",
    "bot_token",
    "mon_token",
    "tgb_pass",
    "ai_key",
    "np_key",
    "zp_merchant",
    "toncenter_key",
    "card_number",
    "giveaway_secret",
    "join_token",
    "api_key",
    "cred_key",
    "tun_removed_tok",
    "node_sig",
    "app_device_key",
    "mig_pass",
    "mig_cmd",
];

fn redact_lines(app: &App, lines: &mut [Value]) {
    let known = known_secrets(app);
    for l in lines.iter_mut() {
        if let Some(m) = l["m"].as_str() {
            let r = crate::util::redact(m, &known);
            l["m"] = json!(r);
        }
    }
}

/// The last `n` lines of these units' journal as [{ts, p, u, m}] (`warnings`: warnings and errors only)
pub fn journal(units: &[String], n: usize, warnings: bool) -> Vec<Value> {
    let mut args: Vec<String> = vec![
        "--no-pager".into(),
        "-o".into(),
        "json".into(),
        "-n".into(),
        n.to_string(),
    ];
    if warnings {
        args.extend([
            "-p".to_string(),
            "warning".to_string(),
            "--since".to_string(),
            "-24h".to_string(),
        ]);
    }
    for u in units {
        args.push("-u".into());
        args.push(u.to_string());
    }
    let argv: Vec<&str> = args.iter().map(|a| a.as_str()).collect();
    let (ok, text) = crate::sys::run("journalctl", &argv, 30);
    if !ok {
        eprintln!("logs: journalctl failed: {}", crate::sys::last_line(&text));
        return vec![
            json!({ "ts": 0, "p": 3, "u": "kanki", "m": format!("the journal could not be read: {}", crate::sys::last_line(&text)) }),
        ];
    }
    let mut lines: Vec<Value> = Vec::new();
    for l in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(l) else {
            continue;
        };
        let msg = match &v["MESSAGE"] {
            Value::String(s) => s.clone(),
            Value::Array(a) => {
                let b: Vec<u8> = a
                    .iter()
                    .filter_map(|x| x.as_u64())
                    .map(|x| x as u8)
                    .collect();
                String::from_utf8_lossy(&b).to_string()
            }
            _ => continue,
        };
        let prio: i64 = v["PRIORITY"]
            .as_str()
            .and_then(|x| x.parse().ok())
            .unwrap_or(6);
        let ts: i64 = v["__REALTIME_TIMESTAMP"]
            .as_str()
            .and_then(|x| x.parse::<i64>().ok())
            .unwrap_or(0)
            / 1_000_000;
        let unit = v["_SYSTEMD_UNIT"]
            .as_str()
            .or(v["SYSLOG_IDENTIFIER"].as_str())
            .unwrap_or("")
            .to_string();
        lines.push(json!({ "ts": ts, "p": prio, "u": unit, "m": msg.chars().take(400).collect::<String>() }));
    }
    lines
}

// ---------------------------------------------------------------- Telegram sales bot
/// The first 6 and last 4 characters of a secret, by character (a byte cut inside a multi-byte one would panic)
fn mask(t: &str) -> String {
    let c: Vec<char> = t.chars().collect();
    if c.len() > 10 {
        format!(
            "{}…{}",
            c[..6].iter().collect::<String>(),
            c[c.len() - 4..].iter().collect::<String>()
        )
    } else {
        String::new()
    }
}

async fn bot_get(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    let t = crate::bot::bot_token(&app);
    let alive = app.bot_alive.load(Ordering::Relaxed);
    Json(json!({
        "token_set": !t.is_empty(), "token_masked": mask(&t), "admins": crate::bot::bot_admins_raw(&app),
        "paused": app.db.on("bot_paused"), "online": !t.is_empty() && crate::util::now() - alive < 120,
        "username": app.db.get("bot_username"), "name": app.db.get("bot_name"),
        // another program polls the same bot (an old panel still running): Telegram answered 409
        "conflict": crate::util::now() - app.db.get("bot_conflict").parse::<i64>().unwrap_or(0) < 300,
        // why Telegram refuses the bot right now ("" = it works)
        "error": app.db.get("bot_poll_error"),
        // the report bot (alerts and backups, its own token)
        "mon_set": !crate::monitor::mon_token(&app).is_empty(), "mon_masked": mask(&crate::monitor::mon_token(&app)),
        "mon_admins": app.db.get("mon_admins"), "mon_username": app.db.get("mon_username"),
        "mon_online": crate::util::now() - app.db.get("mon_alive").parse::<i64>().unwrap_or(0) < 120, "mon_error": app.db.get("mon_error"),
    })).into_response()
}

/// A Telegram bot token as BotFather gives it (`<bot id>:<secret>`): nothing else ever goes into an API path
pub fn valid_bot_token(t: &str) -> bool {
    match t.split_once(':') {
        Some((id, key)) => {
            !id.is_empty()
                && id.len() <= 20
                && id.bytes().all(|c| c.is_ascii_digit())
                && (20..=100).contains(&key.len())
                && key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        }
        None => false,
    }
}

/// Telegram user ids, comma separated (empty = none); the list as it is saved
pub fn admin_ids(a: &str) -> Result<String, String> {
    let ids: Vec<&str> = a
        .split(',')
        .map(|x| x.trim())
        .filter(|x| !x.is_empty())
        .collect();
    if ids.len() > 50 || !ids.iter().all(|x| x.parse::<i64>().is_ok_and(|v| v > 0)) {
        return Err("Admin IDs are numbers, comma separated".into());
    }
    Ok(ids.join(","))
}

async fn bot_put(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "settings");
    // the bot token and the bot admins can make users: an API token cannot change them
    let sensitive = b["token"]
        .as_str()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        || b["admins"].is_string()
        || b["mon_token"].is_string()
        || b["mon_admins"].is_string()
        || b["mon_clear"].as_bool() == Some(true);
    if sensitive {
        if let Err(r) = crate::auth::check_session(&app, &h) {
            return r;
        }
    }
    // everything is checked before anything is written: a refused field leaves every setting as it was
    let token = b["token"]
        .as_str()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let mon_token = b["mon_token"]
        .as_str()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    for t in token.iter().chain(mon_token.iter()) {
        if !valid_bot_token(t) {
            return err(
                StatusCode::BAD_REQUEST,
                "This is not a bot token (BotFather gives 123456:ABC...)",
            );
        }
    }
    let admins = match b["admins"].as_str().map(admin_ids).transpose() {
        Ok(a) => a,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    let mon_admins = match b["mon_admins"].as_str().map(admin_ids).transpose() {
        Ok(a) => a,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    if mon_token.is_some_and(|t| t == crate::bot::bot_token(&app) || token == Some(t)) {
        return err(
            StatusCode::BAD_REQUEST,
            "The report bot needs a different bot from the sales bot",
        );
    }
    let me = match token {
        Some(t) if t != crate::bot::bot_token(&app) => match tg_get_me(&app, t).await {
            Some(me) => Some((t, me)),
            None => return err(StatusCode::BAD_REQUEST, "Telegram rejected this token"),
        },
        _ => None,
    };
    let mon_me = match mon_token {
        Some(t) if t != app.db.get("mon_token") => match tg_get_me(&app, t).await {
            Some(me) => Some((t, me)),
            None => return err(StatusCode::BAD_REQUEST, "Telegram rejected this token"),
        },
        _ => None,
    };
    let mut changed = false;
    let mut put = |k: &str, v: &str| {
        if app.db.get(k) != v {
            app.db.set(k, v);
            changed = true;
        }
    };
    if let Some((t, me)) = &me {
        put("bot_token", t);
        put("bot_username", me["username"].as_str().unwrap_or(""));
        put("bot_name", me["first_name"].as_str().unwrap_or(""));
    }
    if let Some(a) = &admins {
        put("bot_admins", a);
    }
    // the report bot: a token of its own (never the sales bot's), its admins, or off
    if let Some((t, me)) = &mon_me {
        put("mon_token", t);
        put("mon_username", me["username"].as_str().unwrap_or(""));
    }
    if let Some(a) = &mon_admins {
        put("mon_admins", a);
    }
    if b["mon_clear"].as_bool() == Some(true) {
        put("mon_token", "");
        put("mon_username", "");
        put("mon_alive", "");
    }
    // the bots read these at start: the panel restarts only when one of them changed
    if changed {
        restart_self();
    }
    Json(json!({"ok": true, "restarted": changed})).into_response()
}

#[cfg(test)]
mod bot_put_tests {
    use super::*;

    fn session(app: &App) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(
            axum::http::header::AUTHORIZATION,
            format!("Bearer {}", crate::auth::test_session(app))
                .parse()
                .unwrap(),
        );
        h.insert("x-forwarded-for", "203.0.113.73".parse().unwrap());
        h
    }

    /// bad admin ids are refused with nothing written; the panel restarts only when a setting changed
    #[tokio::test]
    async fn the_bot_settings_are_checked_whole_and_restart_only_on_a_change() {
        let app = crate::test_app();
        let h = session(&app);
        for bad in ["12,abc", "-5", "1;2", "0"] {
            let r = bot_put(
                State(app.clone()),
                h.clone(),
                Json(json!({ "admins": bad, "mon_admins": "7" })),
            )
            .await;
            assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{}", bad);
            assert_eq!(
                (app.db.get("bot_admins"), app.db.get("mon_admins")),
                (String::new(), String::new())
            );
        }
        let r = bot_put(
            State(app.clone()),
            h.clone(),
            Json(json!({ "token": "not a token/../x" })),
        )
        .await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let before = RESTARTS.load(std::sync::atomic::Ordering::SeqCst);
        let r = bot_put(
            State(app.clone()),
            h.clone(),
            Json(json!({ "admins": " 11, 22 " })),
        )
        .await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(app.db.get("bot_admins"), "11,22");
        let after_change = RESTARTS.load(std::sync::atomic::Ordering::SeqCst);
        assert!(after_change > before);
        let r = bot_put(
            State(app.clone()),
            h.clone(),
            Json(json!({ "admins": "11,22" })),
        )
        .await;
        let v: Value =
            serde_json::from_slice(&axum::body::to_bytes(r.into_body(), 1 << 16).await.unwrap())
                .unwrap();
        assert_eq!(v["restarted"], json!(false));
        assert!(valid_bot_token("123456:ABCdefGHIjklMNOpqrSTUvwxYZ_-0123"));
        assert!(
            !valid_bot_token("123456:short")
                && !valid_bot_token("abc:ABCdefGHIjklMNOpqrSTUvwxYZ")
                && !valid_bot_token("1:ABCdefGHIjklMNOpqrSTUvwx/../")
        );
    }

    /// removing the bot is a login's action, never an API token's
    #[tokio::test]
    async fn an_api_token_cannot_remove_the_bot() {
        let app = crate::test_app();
        app.db
            .set("bot_token", "123456:ABCdefGHIjklMNOpqrSTUvwxYZ_-0123");
        let t = "bot-del-token-0123456789";
        app.db.exec("INSERT INTO api_tokens(name,hash,prefix,scopes,created,last_used,expires) VALUES('t',?1,'test','settings',0,0,?2)", &[&crate::util::sha256_hex(t), &(crate::util::now() + 3600)]).unwrap();
        let mut h = HeaderMap::new();
        h.insert(
            axum::http::header::AUTHORIZATION,
            format!("Bearer {}", t).parse().unwrap(),
        );
        let r = bot_delete(State(app.clone()), h).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        assert!(!crate::bot::bot_token(&app).is_empty());
        let r = bot_delete(State(app.clone()), session(&app)).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert!(crate::bot::bot_token(&app).is_empty());
    }
}

#[cfg(test)]
pub(crate) async fn bot_put_for_test(app: std::sync::Arc<App>, h: HeaderMap, b: Value) -> Response {
    bot_put(State(app), h, Json(b)).await
}

async fn bot_delete(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    // removing the sales bot stops every sale: a login, never an API token
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    if crate::bot::bot_token(&app).is_empty() {
        return Json(json!({"ok": true, "restarted": false})).into_response();
    }
    app.db.set("bot_token", "");
    app.db.set("bot_username", "");
    app.db.set("bot_name", "");
    restart_self();
    Json(json!({"ok": true})).into_response()
}

pub async fn tg_get_me(app: &App, token: &str) -> Option<Value> {
    if !valid_bot_token(token) {
        return None;
    }
    let r = app
        .http
        .get(format!("https://api.telegram.org/bot{}/getMe", token))
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .ok()?;
    let b = crate::util::body_capped(r, 64 << 10).await.ok()?;
    let v: Value = serde_json::from_slice(&b).ok()?;
    if v["ok"].as_bool() == Some(true) {
        Some(v["result"].clone())
    } else {
        None
    }
}

async fn bot_test(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    let t = crate::bot::bot_token(&app);
    if t.is_empty() {
        return err(StatusCode::BAD_REQUEST, "no bot token");
    }
    match tg_get_me(&app, &t).await {
        Some(me) => Json(json!({"ok": true, "username": me["username"], "name": me["first_name"]}))
            .into_response(),
        None => Json(json!({"ok": false, "error": "cannot reach Telegram or token invalid"}))
            .into_response(),
    }
}

async fn bot_pause(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    let v = if app.db.on("bot_paused") { "0" } else { "1" };
    app.db.set("bot_paused", v);
    Json(json!({"ok": true, "paused": v == "1"})).into_response()
}

// ---------------------------------------------------------------- bulk
/// The most users one bulk request may change
const BULK_MAX: usize = 1000;

async fn bulk(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "users:write");
    let Some(raw) = b["ids"].as_array() else {
        return err(StatusCode::BAD_REQUEST, "ids: a list of user ids");
    };
    // 3.68: one request changes at most this many users (each change is a database write and a sync)
    if raw.len() > BULK_MAX {
        return err(
            StatusCode::BAD_REQUEST,
            &format!("at most {} users at once", BULK_MAX),
        );
    }
    // 3.85: every id is a user id (none silently left out), each once; the action is known before any user changes
    let mut ids: Vec<i64> = Vec::with_capacity(raw.len());
    for x in raw {
        match x.as_i64() {
            Some(i) if i > 0 => {
                if !ids.contains(&i) {
                    ids.push(i);
                }
            }
            _ => return err(StatusCode::BAD_REQUEST, "ids: a list of user ids"),
        }
    }
    if ids.is_empty() {
        return err(StatusCode::BAD_REQUEST, "no users chosen");
    }
    let action = b["action"].as_str().unwrap_or("").to_string();
    if let Err(e) = crate::api::check_user_action(&action, &b) {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    let mut failed: Vec<Value> = vec![];
    for id in &ids {
        if let Err(e) = crate::api::user_action(&app, *id, &action, &b) {
            failed.push(json!({ "id": id, "error": e }));
        }
    }
    if failed.len() < ids.len() {
        crate::api::spawn_sync(&app);
    }
    let users: Vec<Value> = ids
        .iter()
        .filter_map(|i| app.db.user(*i))
        .map(|u| user_json(&app, &u))
        .collect();
    Json(json!({"ok": failed.is_empty(), "count": ids.len() - failed.len(), "failed": failed, "users": users})).into_response()
}

// ---------------------------------------------------------------- self-update (GitHub Releases "latest")
pub fn repo() -> String {
    std::env::var("KANKI_REPO")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| read("/etc/kanki/repo").trim().to_string())
}

/// The GitHub repository of kanki-tunnel (its install script and releases): KANKI_TUNNEL_REPO, else the default
pub fn tunnel_repo() -> String {
    std::env::var("KANKI_TUNNEL_REPO")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| {
            s.split('/').count() == 2
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b))
        })
        .unwrap_or_else(|| "kankiturk8770/kanki-tunnel".to_string())
}

pub async fn latest_version(app: &App) -> Result<String, String> {
    let r = repo();
    if r.is_empty() {
        return Err("GitHub repo is not configured (/etc/kanki/repo)".into());
    }
    let url = format!(
        "https://github.com/{}/releases/download/latest/version.txt",
        r
    );
    let res = app
        .http
        .get(&url)
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("cannot read {} ({})", url, res.status()));
    }
    let b = crate::util::body_capped(res, 256).await?;
    Ok(String::from_utf8_lossy(&b).trim().to_string())
}

pub fn newer(latest: &str, cur: &str) -> bool {
    let p = |s: &str| -> Vec<u64> {
        s.trim_start_matches('v')
            .split('.')
            .map(|x| x.parse().unwrap_or(0))
            .collect()
    };
    p(latest) > p(cur)
}

/// GET /api/update/check?cached=1 → { current, latest, available, servers: [names of the ones on an older
/// version] }. `cached`: the page asks often, GitHub is asked every half hour
async fn update_check(
    State(app): St,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    guard!(app, h, "admin");
    static LAST: std::sync::Mutex<Option<(i64, String)>> = std::sync::Mutex::new(None);
    let t = crate::util::now();
    let held = LAST
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .filter(|(at, _)| q.contains_key("cached") && t - at < 1800);
    let (latest, error) = match held {
        Some((_, v)) => (v, String::new()),
        None => match latest_version(&app).await {
            Ok(v) => {
                *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((t, v.clone()));
                (v, String::new())
            }
            Err(e) => (String::new(), e),
        },
    };
    let top = if newer(&latest, crate::VERSION) {
        latest.as_str()
    } else {
        crate::VERSION
    };
    let old: Vec<String> = crate::agents::versions(&app)
        .into_iter()
        .filter(|(_, v)| newer(top, v))
        .map(|(name, _)| name)
        .collect();
    Json(json!({
        "current": crate::VERSION, "latest": latest, "error": error, "signed": crate::release::signing_active(),
        "available": !latest.is_empty() && newer(&latest, crate::VERSION), "servers": old,
    }))
    .into_response()
}

/// The largest program an update downloads
const UPDATE_MAX: usize = 256 << 20;

/// Download, verify the minisign signature (3.69: with the key built into this program, before the file is ever
/// started), verify sha256, swap binary, restart
pub async fn self_update(app: &App) -> Result<String, String> {
    // a build without the release key updates nothing by itself (an unsigned file would run as root)
    if !crate::release::signing_active() {
        return Err("this build has no update signing key: signed updates are off, update by hand (install.sh)".into());
    }
    let r = repo();
    if r.is_empty() {
        return Err("GitHub repo is not configured".into());
    }
    // 3.85: one update at a time (two would download twice and swap the program under each other); a second one
    // is told so at once
    static UPDATING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = UPDATING
        .try_lock()
        .map_err(|_| "an update is already running".to_string())?;
    let base = format!("https://github.com/{}/releases/download/latest", r);
    // every download is read at most to its limit while it streams, and only after a 2xx answer
    let fetch = |name: &str, max: usize, secs: u64| {
        let req = app
            .http
            .get(format!("{}/{}", base, name))
            .timeout(std::time::Duration::from_secs(secs))
            .send();
        let name = name.to_string();
        async move {
            let res = req.await.map_err(|e| format!("{}: {}", name, e))?;
            if !res.status().is_success() {
                return Err(format!(
                    "{}: the release has no such file ({}): update aborted",
                    name,
                    res.status()
                ));
            }
            crate::util::body_capped(res, max)
                .await
                .map_err(|e| format!("{}: {}", name, e))
        }
    };
    let bytes = fetch("kanki-panel", UPDATE_MAX, 300).await?;
    let sig = String::from_utf8(fetch("kanki-panel.minisig", 4 << 10, 30).await?)
        .map_err(|_| "the signature is not text: update aborted".to_string())?;
    let v = crate::release::verify_update(&bytes, &sig)
        .map_err(|e| format!("signature check failed, update aborted: {}", e))?;
    // never back to an older program: the version is the signed one (a replayed old release is refused)
    let signed_ver = v
        .version()
        .ok_or("the signature names no version: update aborted")?;
    if newer(crate::VERSION, &signed_ver) {
        return Err(format!(
            "the release ({}) is older than this program ({}): not installed",
            signed_ver,
            crate::VERSION
        ));
    }
    let sum = fetch("kanki-panel.sha256", 1 << 10, 30).await?;
    let want = String::from_utf8_lossy(&sum)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_lowercase();
    if want.is_empty() || !crate::release::matches(&bytes, &want) {
        return Err("checksum mismatch, update aborted".into());
    }
    let path = crate::util::exe_path().map_err(|e| e.to_string())?;
    // the panel: its database as it is now stays beside it (a later version may change it on its first start)
    if std::env::args().nth(1).as_deref() != Some("node") {
        app.db
            .copy_to(&format!("{}/before-update.db", app.data_dir()))
            .map_err(|e| format!("the database could not be copied, update aborted: {}", e))?;
    }
    // writing the file and test-running it (up to 20 s) must not hold an async worker; only a signed file gets here
    tokio::task::spawn_blocking(move || crate::util::swap_program(&path, &bytes))
        .await
        .map_err(|e| e.to_string())??;
    // the agents that update from this panel check the same signature
    if let Err(e) = crate::release::save_own_signature(&sig) {
        eprintln!("update: {}", e);
    }
    crate::util::restart_siblings();
    restart_self();
    Ok(signed_ver)
}

async fn update_apply(State(app): St, h: HeaderMap) -> Response {
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    match self_update(&app).await {
        Ok(v) => Json(json!({"ok": true, "version": v})).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, &e),
    }
}

/// OpenVPN is not part of Kanki any more. A server installed by a very old version (its settings file
/// still has OVPN_ lines) may still run it: its services stop and go, its configs in
/// /etc/openvpn/server and its firewall ports are removed, and the OVPN_ lines leave the settings file.
/// Only when those lines are there (Kanki put OpenVPN on this server), so an OpenVPN of the owner's own
/// is never touched. Blocking; cheap when there is nothing to do.
pub fn drop_legacy_openvpn() {
    const ENVF: &str = "/etc/kanki/kanki.env";
    let Ok(t) = std::fs::read_to_string(ENVF) else {
        return;
    };
    let ours: Vec<&str> = t
        .lines()
        .filter(|l| l.trim_start().starts_with("OVPN_"))
        .collect();
    if ours.is_empty() {
        return;
    }
    // the ports Kanki opened for it (OVPN_UDP_PORT=1194 …)
    let ports: Vec<(u16, bool)> = ours
        .iter()
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| k.trim().ends_with("_PORT"))
        .filter_map(|(k, v)| {
            v.trim()
                .trim_matches('"')
                .parse::<u16>()
                .ok()
                .map(|p| (p, k.contains("UDP")))
        })
        .collect();
    let dir = "/etc/openvpn/server";
    let units: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .strip_suffix(".conf")
                        .map(|n| n.to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    for u in &units {
        if u.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            unit_off(&format!("openvpn-server@{}", u));
        }
    }
    for (p, udp) in &ports {
        let r = crate::fw::rule(*p, *udp);
        if crate::fw::valid_rule(&r) {
            crate::fw::delete_rule(&r);
        }
    }
    if let Err(e) = std::fs::remove_dir_all(dir) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("OpenVPN: {}: {}", dir, e);
        }
    }
    let kept: Vec<&str> = t
        .lines()
        .filter(|l| !l.trim_start().starts_with("OVPN_"))
        .collect();
    if let Err(e) = crate::util::write_private(ENVF, &(kept.join("\n") + "\n")) {
        eprintln!("OpenVPN: {}: {}", ENVF, e);
    }
    eprintln!(
        "OpenVPN of an old Kanki version removed from this server ({} service(s), {} port(s))",
        units.len(),
        ports.len()
    );
}

#[cfg(test)]
mod conf_port_tests {
    #[test]
    fn a_comment_after_the_port_is_not_part_of_it() {
        assert_eq!(
            super::port_of_line("[Interface]\nListenPort = 51820 # moved\n", "ListenPort"),
            Some(51820)
        );
        assert_eq!(
            super::port_of_line("HY2_PORT=\"8443\"\n", "HY2_PORT"),
            Some(8443)
        );
        assert_eq!(
            super::port_of_line("ListenPort = 70000\n", "ListenPort"),
            None
        );
        assert_eq!(
            super::port_of_line("# ListenPort = 1\n", "ListenPort"),
            None
        );
    }
    /// 3.85: a token with multi-byte characters is cut by character, never inside one
    #[test]
    fn a_masked_secret_keeps_whole_characters() {
        assert_eq!(super::mask("123456:ABCDEFGHijkl"), "123456…ijkl");
        assert_eq!(super::mask("توکنِ‌خیلی‌بلندِ‌ربات"), "توکنِ‌…ربات");
        assert_eq!(super::mask("short"), "");
        assert_eq!(super::mask("ééééééééééé"), "éééééé…éééé");
    }
}

#[cfg(test)]
mod restart_noise_tests {
    use serde_json::json;

    #[test]
    fn refusals_while_the_panel_restarts_are_not_errors_but_others_are() {
        let mut l = vec![
            json!({"ts": 1000, "p": 6, "u": "init.scope", "m": "kanki-panel.service: Deactivated successfully."}),
            json!({"ts": 1001, "p": 3, "u": "caddy.service", "m": "{\"level\":\"error\",\"msg\":\"dial tcp 127.0.0.1:29332: connect: connection refused\"}"}),
            json!({"ts": 1003, "p": 6, "u": "init.scope", "m": "Started kanki-panel.service - Kanki (kanki-panel)."}),
            json!({"ts": 1040, "p": 3, "u": "caddy.service", "m": "{\"level\":\"error\",\"msg\":\"aborting with incomplete response\"}"}),
            // long after the restart: the panel is really down
            json!({"ts": 5000, "p": 3, "u": "caddy.service", "m": "{\"level\":\"error\",\"msg\":\"dial tcp 127.0.0.1:29332: connect: connection refused\"}"}),
            // another upstream (not the panel) refusing at the restart: a real error
            json!({"ts": 1002, "p": 3, "u": "caddy.service", "m": "dial tcp 127.0.0.1:8443: connect: connection refused"}),
        ];
        super::mark_restart_noise(&mut l, "29332");
        let p: Vec<i64> = l.iter().map(|x| x["p"].as_i64().unwrap()).collect();
        assert_eq!(p, vec![6, 6, 6, 6, 3, 3]);
        assert_eq!(l[1]["restart"], true);
        assert!(l[4].get("restart").is_none());
    }
}
