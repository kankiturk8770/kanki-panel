//! The panel's servers and their agents: the server registry (`TServer`), what each agent reports (version,
//! firewall, listeners, machine stats), the firewall guard, updates and server removals. Tunnels are not here:
//! they live on the kanki-tunnel controller (`crate::tunnelapi`).

pub mod agent;
pub mod ktupdate;

use crate::api::err;
use crate::guard;
use crate::util::{self, now, rand_token};
use crate::App;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

type St = State<Arc<App>>;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct TServer {
    pub id: String,
    pub name: String,
    pub token: String,
    /// address other servers dial (domain or IP); empty = the IP the agent was seen from
    pub addr: String,
    pub created: i64,
    /// "iran" | "abroad" ("" = not set yet: guessed from what the server does)
    pub loc: String,
    /// the VPN node of the same machine ("" = none, or not found yet): one server in the panel
    pub node: String,
    /// one-time token the VPN part of this machine joins with ("" = none pending) and when it ends
    pub join: String,
    pub join_exp: i64,
    /// the VPN serves users once it joins (off for a relay that only carries tunnels)
    pub vpn: bool,
    /// UDP ports the VPN part is to use, unique among all servers: [WireGuard, AmneziaWG, Hysteria2]
    pub ports: Vec<u16>,
    /// domain of the machine (for a real certificate of its VPN part; "" = self-signed)
    pub domain: String,
    /// when the panel asked the agent to install the VPN part (0 = not asked)
    pub setup_at: i64,
    /// «without SSL» when it was added: the installer takes a self-signed certificate (KANKI_SSL=0)
    pub no_ssl: bool,
    /// the firewall guard: ufw on with only Kanki's ports and SSH open (`fw::guard_tick`)
    pub fw_guard: bool,
    /// the machine is being replaced (a dead or filtered server moved to a new one): the next join with
    /// `join` updates the existing node `node` instead of adding one, and keeps its cores and ports
    pub replace: bool,
    /// the cores chosen when the server was added (wg, awg, hy2): switched on when it
    /// joins, the rest stay off. Empty = a server from before: everything installed and off, as always.
    pub cores: Vec<String>,
    /// its agent has sent a signed report (3.65): from then on an unsigned one (the bare token of an
    /// older agent) is refused for it
    pub signed: bool,
    /// 3.69: its agent signed a download request (program, Hysteria2, Xray): the token in the body is refused for
    /// it from then on
    pub signed_dl: bool,
}

#[derive(Clone, Default)]
struct Seen {
    at: i64,
    version: String,
    ip: String,
    /// the firewall ports Kanki opened here, and the open ones nothing uses (see `fw::report`)
    fw: Value,
    /// every port listened on from outside: [[port, udp, program, unit], ...] (Null = older agent)
    listen: Value,
    /// the VPN install the panel asked for: {state, code, tail} (Null = none)
    setup: Value,
    /// CPU, memory, disk, uptime and sockets of the machine (`admin::node_stats`; Null = older agent)
    stats: Value,
}

fn seen() -> &'static Mutex<HashMap<String, Seen>> {
    static S: OnceLock<Mutex<HashMap<String, Seen>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

fn load<T: for<'de> Deserialize<'de>>(app: &App, key: &str) -> Vec<T> {
    serde_json::from_str(&app.db.get(key)).unwrap_or_default()
}

pub(crate) fn servers(app: &App) -> Vec<TServer> {
    load(app, "tun_servers")
}

pub(crate) fn save_servers(app: &App, v: &[TServer]) {
    // 3.85: a list that cannot be written is not replaced by an empty one (that dropped every server)
    match serde_json::to_string(v) {
        Ok(j) => app.db.set("tun_servers", &j),
        Err(e) => eprintln!("tunnel servers not saved: {e}"),
    }
}

/// 3.85: one read-modify-write of the server list at a time: take this before `servers()` and keep it until
/// `save_servers()` (two admins, an agent report and the panel's own loops saving at once lost all changes but the
/// last). With both lists: servers first, then tunnels. A std lock: never held over an `.await`.
pub(crate) fn servers_edit() -> std::sync::MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

fn local_name(app: &App) -> String {
    app.env
        .get("LOCAL_NAME")
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Main".into())
}

/// The address other servers use to reach server `sid`.
pub(crate) fn host_of(app: &App, sid: &str) -> String {
    if sid == "local" {
        let a = app.db.get("tun_local_addr");
        if !a.trim().is_empty() {
            return a.trim().to_string();
        }
        return app.env.get("DOMAIN").cloned().unwrap_or_default();
    }
    let s = servers(app).into_iter().find(|s| s.id == sid);
    if let Some(s) = s {
        if !s.addr.trim().is_empty() {
            return s.addr.trim().to_string();
        }
    }
    seen()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(sid)
        .map(|x| x.ip.clone())
        .unwrap_or_default()
}

/// What the panel last heard from agent `sid`: (when, version, address, VPN install state).
/// The machine stats a tunnel server last sent (Null = none yet, or an older agent)
/// The last warnings and errors each agent reported (server id -> [{ts, p, u, m}])
fn agent_logs() -> &'static Mutex<HashMap<String, Value>> {
    static L: OnceLock<Mutex<HashMap<String, Value>>> = OnceLock::new();
    L.get_or_init(Default::default)
}

pub(crate) fn agent_log_lines(sid: &str) -> Value {
    agent_logs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(sid)
        .cloned()
        .unwrap_or_else(|| json!([]))
}

pub(crate) fn agent_stats(sid: &str) -> Value {
    seen()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(sid)
        .map(|x| x.stats.clone())
        .unwrap_or(Value::Null)
}

/// One server asked to update (Servers > ⋯ > Update): until when it may take the panel's program
fn update_one_until(app: &App, sid: &str) -> i64 {
    serde_json::from_str::<HashMap<String, i64>>(&app.db.get("tun_update_one"))
        .unwrap_or_default()
        .get(sid)
        .copied()
        .unwrap_or(0)
}

/// Lets one tunnel server (an Iran server too) take the panel's program in the next 15 minutes
pub(crate) fn ask_update_one(app: &App, sid: &str) {
    let t = now();
    let mut m: HashMap<String, i64> =
        serde_json::from_str(&app.db.get("tun_update_one")).unwrap_or_default();
    m.retain(|_, until| *until > t);
    m.insert(sid.to_string(), t + 900);
    app.db.set(
        "tun_update_one",
        &serde_json::to_string(&m).unwrap_or_else(|_| "{}".into()),
    );
}

pub(crate) fn agent_state(sid: &str) -> Option<(i64, String, String, Value)> {
    seen()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(sid)
        .map(|x| (x.at, x.version.clone(), x.ip.clone(), x.setup.clone()))
}

/// Tests: agent `sid` reported just now with `version`
#[cfg(test)]
pub(crate) fn test_seen(sid: &str, version: &str) {
    seen().lock().unwrap_or_else(|e| e.into_inner()).insert(
        sid.to_string(),
        Seen {
            at: now(),
            version: version.to_string(),
            ..Default::default()
        },
    );
}

/// The address an agent server last reported from.
pub(crate) fn seen_ip(sid: &str) -> Option<String> {
    seen()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(sid)
        .map(|x| x.ip.clone())
        .filter(|x| !x.is_empty())
}

/// "iran" or "abroad" when written, else "".
fn clean_loc(v: &str) -> String {
    if v == "iran" || v == "abroad" {
        v.to_string()
    } else {
        String::new()
    }
}

/// id -> (location, guessed) of every server, the panel's own ("local") included.
pub(crate) fn server_locs(app: &App) -> HashMap<String, (String, bool)> {
    let mut m = HashMap::new();
    let local = clean_loc(&app.db.get("tun_local_loc"));
    m.insert(
        "local".to_string(),
        if local.is_empty() {
            ("abroad".to_string(), true)
        } else {
            (local, false)
        },
    );
    for s in servers(app) {
        let set = clean_loc(&s.loc);
        if !set.is_empty() {
            m.insert(s.id, (set, false));
            continue;
        }
        // a guess: the entry of a tunnel, or the subscription relay, is an Iran server
        let iran =
            crate::tunnelapi::has_entry(&s.id) || crate::subiran::settings(app).server == s.id;
        m.insert(
            s.id.clone(),
            (if iran { "iran" } else { "abroad" }.to_string(), true),
        );
    }
    // a server's IP country beats a guess (an Iran IP = Iran server, any other = abroad)
    let ccs = crate::exitgeo::all_cc(app);
    for (id, v) in m.iter_mut() {
        if v.1 {
            if let Some(c) = ccs
                .get(&crate::exitgeo::srv_key(id))
                .filter(|c| c.len() == 2)
            {
                *v = (
                    if c == "IR" {
                        "iran".into()
                    } else {
                        "abroad".into()
                    },
                    false,
                );
            }
        }
    }
    m
}

/// Every server as the panel pages show it (the panel's own first): its address, where it is, its agent's last
/// report
pub(crate) fn servers_json(app: &App) -> Vec<Value> {
    let t = now();
    let locs = server_locs(app);
    let ccs = crate::exitgeo::all_cc(app);
    let cc_of = |id: &str| {
        ccs.get(&crate::exitgeo::srv_key(id))
            .cloned()
            .unwrap_or_default()
    };
    let loc = |id: &str| locs.get(id).cloned().unwrap_or((String::new(), true));
    let sn = seen().lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut v = vec![json!({
        "id": "local", "name": local_name(app), "local": true, "addr": app.db.get("tun_local_addr"),
        "host": host_of(app, "local"), "online": true, "last_seen": t, "version": crate::VERSION,
        "loc": loc("local").0, "loc_guess": loc("local").1, "cc": cc_of("local"),
    })];
    for s in servers(app) {
        let x = sn.get(&s.id).cloned().unwrap_or_default();
        v.push(json!({
            "id": s.id, "name": s.name, "local": false, "addr": s.addr, "host": host_of(app, &s.id),
            "node": s.node, "ip": x.ip, "online": x.at > 0 && t - x.at < 20, "last_seen": x.at,
            "version": x.version, "loc": loc(&s.id).0, "loc_guess": loc(&s.id).1, "cc": cc_of(&s.id),
        }));
    }
    v
}

/// id -> name of every agent server.
pub(crate) fn server_names(app: &App) -> HashMap<String, String> {
    servers(app).into_iter().map(|s| (s.id, s.name)).collect()
}

/// The address to remember for a node: keep the real one we already have when a new report arrives
/// with no usable source IP (empty or loopback), so a node's tunnels are not restarted for nothing.
fn sticky_ip(prev: &str, fresh: &str) -> String {
    // 3.85: any loopback (an IPv6 proxy hands "::1") is no address of the node
    let loop_or_empty = |x: &str| {
        x.is_empty()
            || x.parse::<std::net::IpAddr>()
                .map(|a| a.is_loopback())
                .unwrap_or(false)
    };
    let bogus = loop_or_empty(fresh);
    let good_prev = !loop_or_empty(prev);
    if bogus && good_prev {
        prev.to_string()
    } else {
        fresh.to_string()
    }
}

/// 3.69: a server agent's download request (`/tunnel/binary`, `/tunnel/hy2bin`, `/tunnel/xraybin`): signed with
/// its token (`sign`, path `path`), or, until that server once signed one, the token in the body as before.
/// The server on success.
#[allow(clippy::result_large_err)] // the error is the ready axum answer
pub(crate) fn agent_dl_auth(
    app: &App,
    h: &HeaderMap,
    path: &str,
    raw: &[u8],
    b: &Value,
) -> Result<TServer, Response> {
    let id = b["id"].as_str().unwrap_or("");
    let Some(s) = servers(app).into_iter().find(|s| s.id == id) else {
        return Err((StatusCode::GONE, "unknown server").into_response());
    };
    if crate::sign::is_signed(h) {
        if let Err(r) = crate::sign::verify(&s.token, h, "POST", path, raw, now()) {
            return Err(err(StatusCode::UNAUTHORIZED, r.text()));
        }
        if !s.signed_dl {
            let _edit = servers_edit();
            let mut list = servers(app);
            if let Some(x) = list.iter_mut().find(|x| x.id == s.id) {
                x.signed_dl = true;
                save_servers(app, &list);
            }
        }
        return Ok(s);
    }
    if s.signed_dl {
        return Err(err(
            StatusCode::UNAUTHORIZED,
            crate::sign::Refusal::Unsigned.text(),
        ));
    }
    let token = b["token"].as_str().unwrap_or("");
    if token.is_empty() || !util::ct_eq(token, &s.token) {
        return Err(err(StatusCode::FORBIDDEN, "wrong token"));
    }
    Ok(s)
}

/// 3.69: the answer to a signed request of a server agent is signed too (its token, bound to the request's
/// nonce, the status and the body); an answer to an unsigned one (an agent from before) is left unsigned
pub(crate) fn signed_answer(
    token: &str,
    h: &HeaderMap,
    status: StatusCode,
    headers: &[(&'static str, String)],
    body: Vec<u8>,
) -> Response {
    let sig = crate::sign::nonce_of(h)
        .map(|n| crate::sign::reply_headers(token, &n, status.as_u16(), &body))
        .unwrap_or_default();
    let mut res = (status, body).into_response();
    for (k, v) in headers.iter().chain(sig.iter()) {
        if let Ok(v) = axum::http::HeaderValue::from_str(v) {
            res.headers_mut().insert(*k, v);
        }
    }
    res
}

/// `signed_answer` of a JSON value
pub(crate) fn signed_json(token: &str, h: &HeaderMap, status: StatusCode, v: &Value) -> Response {
    signed_answer(
        token,
        h,
        status,
        &[("content-type", "application/json".to_string())],
        serde_json::to_vec(v).unwrap_or_default(),
    )
}

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/api/tunnels/servers", post(server_add))
        .route(
            "/api/tunnels/servers/:id",
            delete(server_del).put(server_edit),
        )
        .route(
            "/api/tunnels/servers/:id/free-ports",
            post(server_free_ports),
        )
        .route("/api/tunnels/servers/:id/ssl-retry", post(server_ssl_retry))
        .route("/api/tunnels/servers/:id/health", get(server_health))
        .route("/api/tunnels/servers/:id/ports", get(server_ports))
        .route(
            "/api/tunnels/servers/:id/firewall",
            get(server_fw).post(server_fw_close),
        )
        .route(
            "/api/tunnels/servers/:id/firewall-guard",
            post(server_guard),
        )
        .route("/api/firewall/guard", get(guard_list).post(guard_all))
        .route("/api/removals/:id", get(removal_get))
        .route("/tunnel/agent", post(agent_report))
        .route("/tunnel/binary", post(agent_binary))
        .route(ktupdate::KT_PATH, post(agent_kt_binary))
        .route("/api/update-all", post(update_all))
        .route(
            "/api/auto-update",
            get(auto_update_get).put(auto_update_put),
        )
}

/// (server id, its public address) of every tunnel server and the panel server, for their flags
pub fn server_hosts(app: &App) -> Vec<(String, String)> {
    let mut v = vec![("local".to_string(), host_of(app, "local"))];
    for s in servers(app) {
        let h = seen_ip(&s.id).unwrap_or_else(|| host_of(app, &s.id));
        v.push((s.id.clone(), h));
    }
    v.retain(|(_, h)| !h.is_empty());
    v
}

/// 3.85: a host the panel writes into agent configs, unit files, YAML and URLs (a server address, `target`, `dial`,
/// `sni`, `host`): a DNS name, an IPv4 or an IPv6 address (brackets allowed), or empty. Anything else is refused,
/// not stripped: a newline, space or quote there split a line of a config on the server
pub(crate) fn host_field(what: &str, v: &str) -> Result<String, String> {
    let v = v.trim();
    if v.is_empty() {
        return Ok(String::new());
    }
    let bad = || Err(format!("{what} must be a domain name or an IP address"));
    let bare = v.strip_prefix('[').and_then(|x| x.strip_suffix(']'));
    if let Some(b) = bare {
        return if b.parse::<std::net::Ipv6Addr>().is_ok() {
            Ok(v.to_string())
        } else {
            bad()
        };
    }
    if v.parse::<std::net::IpAddr>().is_ok() {
        return Ok(v.to_string());
    }
    let label_ok = |l: &str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    if v.len() <= 253 && v.split('.').all(label_ok) {
        Ok(v.to_string())
    } else {
        bad()
    }
}

/// The ports server `sid` listens on from outside right now: (port, udp, program, unit). None = not
/// known (an agent older than 3.7.0, or no report yet).
pub(crate) fn listening_on(sid: &str) -> Option<Vec<(u16, bool, String, String)>> {
    if sid == "local" {
        return Some(crate::certbot::listeners());
    }
    let sn = seen().lock().unwrap_or_else(|e| e.into_inner());
    let x = sn.get(sid)?;
    if now() - x.at > 60 {
        return None;
    }
    let a = x.listen.as_array()?;
    Some(
        a.iter()
            .filter_map(|e| {
                Some((
                    e[0].as_u64()? as u16,
                    e[1].as_bool()?,
                    e[2].as_str().unwrap_or("").to_string(),
                    e[3].as_str().unwrap_or("").to_string(),
                ))
            })
            .collect(),
    )
}

/// A port another program holds on server `sid` right now (live): its name for the error, None when it
/// is free, held by `own` (the service that will use it), or the server has not said.
pub(crate) fn port_busy(
    app: &App,
    sid: &str,
    port: u16,
    udp: bool,
    own: &[&str],
) -> Option<String> {
    let l = listening_on(sid)?;
    let (_, prog, unit) = l
        .into_iter()
        .map(|(p, u, prog, unit)| ((p, u), prog, unit))
        .find(|(k, _, _)| *k == (port, udp))?;
    if own.contains(&unit.as_str()) {
        return None;
    }
    let srv = if sid == "local" {
        local_name(app)
    } else {
        server_names(app)
            .get(sid)
            .cloned()
            .unwrap_or(sid.to_string())
    };
    Some(format!(
        "{} port {} on {} is already used by {}: pick another port",
        if udp { "UDP" } else { "TCP" },
        port,
        srv,
        holder_name(&prog, &unit)
    ))
}

/// What a program holding a port is called in an error
fn holder_name(prog: &str, unit: &str) -> String {
    match unit {
        "kanki-dns.service" => "Kanki DNS".into(),
        "kanki-xray.service" => "Xray".into(),
        "kanki-tunnel.service" => "a Kanki tunnel".into(),
        "kanki-tunnel-agent.service" => "a Kanki tunnel".into(),
        "kanki-panel.service" => "the panel itself or the subscription link".into(),
        "" if prog == "kernel" => "WireGuard / AmneziaWG".into(),
        "" if prog == "?" || prog.is_empty() => "another program".into(),
        "" => prog.to_string(),
        u => format!("{} ({})", prog, u.trim_end_matches(".service")),
    }
}

/// Live check from the tunnel form: which of these ports are taken on a server
/// GET /api/tunnels/servers/:id/ports → { known: bool, used: [{port, proto, by}] }
async fn server_ports(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    match listening_on(&id) {
        None => Json(json!({ "known": false, "used": [] })).into_response(),
        Some(l) => Json(json!({
            "known": true,
            "used": l.into_iter().map(|(p, u, prog, unit)| json!({ "port": p, "proto": if u { "udp" } else { "tcp" }, "by": holder_name(&prog, &unit), "kanki": unit.starts_with("kanki") })).collect::<Vec<_>>(),
        }))
        .into_response(),
    }
}

/// What the panel saw just before it asked a server for the guard: the tunnels up then (they must stay
/// up) and when; the server's node must sync after that too
#[derive(Clone)]
struct GuardWatch {
    /// when the panel first saw the guard on and not confirmed yet (the panel's clock; 0 = not yet)
    seen_on: i64,
    tunnels_up: Vec<String>,
}

fn guard_watch() -> &'static Mutex<HashMap<String, GuardWatch>> {
    static G: OnceLock<Mutex<HashMap<String, GuardWatch>>> = OnceLock::new();
    G.get_or_init(Default::default)
}

/// servers that get `fw_fresh` once (a press of the switch: an earlier failure note is forgotten)
fn guard_fresh() -> &'static Mutex<HashSet<String>> {
    static G: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    G.get_or_init(Default::default)
}

/// the panel waits this long after the guard went on before it judges (the node syncs every few seconds)
const GUARD_SETTLE: i64 = 25;
/// … and gives up this long after it (well before the server's own `fw::GUARD_CONFIRM_SECS`)
const GUARD_GIVE_UP: i64 = 120;

/// The ids of the controller's tunnels through server `sid` that are up now
fn tunnels_up_of(sid: &str) -> Vec<String> {
    crate::tunnelapi::snapshot()
        .routes
        .iter()
        .filter(|r| r.up && (r.entry == sid || r.exit == sid))
        .map(|r| r.id.clone())
        .collect()
}

/// whether the guard is asked for server `sid`
pub fn guard_wanted(app: &App, sid: &str) -> bool {
    if sid == "local" {
        return app.db.get("fw_guard_local") == "1";
    }
    servers(app).iter().any(|s| s.id == sid && s.fw_guard)
}

fn set_guard(app: &App, sid: &str, on: bool) {
    if sid == "local" {
        app.db.set("fw_guard_local", if on { "1" } else { "0" });
        return;
    }
    let _edit = servers_edit();
    let mut list = servers(app);
    if let Some(s) = list.iter_mut().find(|s| s.id == sid) {
        s.fw_guard = on;
    }
    save_servers(app, &list);
}

/// The panel's answer about the guard to server `sid` that reported `g` (`fw::Guard`): (asked for it,
/// confirm it works). It confirms once the server's node synced after the guard went on and every tunnel
/// that was up before is up again; it gives up (and turns the switch off) when that does not happen.
fn guard_answer(app: &App, sid: &str, g: &Value) -> (bool, bool) {
    let want = guard_wanted(app, sid);
    if !want {
        guard_watch()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(sid);
        return (false, false);
    }
    let (on, confirmed) = (
        g["on"].as_bool() == Some(true),
        g["confirmed"].as_bool() == Some(true),
    );
    let note = g["note"].as_str().unwrap_or("");
    // the server could not, or rolled it back: the switch goes off and says why
    if !on && !note.is_empty() {
        set_guard(app, sid, false);
        app.db.set(&format!("fw_guard_note_{}", sid), note);
        guard_watch()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(sid);
        return (false, false);
    }
    if !on || confirmed {
        return (true, false);
    }
    let t = now();
    // times on the panel's own clock (the server's may differ)
    let watch = {
        let mut gw = guard_watch().lock().unwrap_or_else(|e| e.into_inner());
        // a panel restarted meanwhile knows no tunnels from before: only the VPN part is checked
        let w = gw.entry(sid.to_string()).or_insert(GuardWatch {
            seen_on: 0,
            tunnels_up: vec![],
        });
        if w.seen_on == 0 {
            w.seen_on = t;
        }
        w.clone()
    };
    let since = watch.seen_on;
    if t - since < GUARD_SETTLE {
        return (true, false);
    }
    // the VPN part of the machine: the panel reached it after the firewall went on
    let node_id = if sid == "local" {
        String::new()
    } else {
        servers(app)
            .into_iter()
            .find(|s| s.id == sid)
            .map(|s| s.node)
            .unwrap_or_default()
    };
    let node_ok = node_id.is_empty()
        || app
            .db
            .node(&node_id)
            .map(|n| !n.enabled || (n.online && n.last_sync >= since))
            .unwrap_or(true);
    let up = tunnels_up_of(sid);
    let tunnels_ok = watch.tunnels_up.iter().all(|id| up.contains(id));
    if node_ok && tunnels_ok {
        guard_watch()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(sid);
        return (true, true);
    }
    if t - since > GUARD_GIVE_UP {
        let why = if !node_ok {
            "the panel could not reach this server's VPN part with the firewall on"
        } else {
            "a tunnel of this server did not come back with the firewall on"
        };
        set_guard(app, sid, false);
        app.db.set(&format!("fw_guard_note_{}", sid), why);
        guard_watch()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(sid);
        // the switch is off: the server turns ufw off on this very answer
        return (false, false);
    }
    (true, false)
}

/// { on }: the guard of one server ("local" = the panel's own)
async fn server_guard(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    let on = b["on"].as_bool().unwrap_or(false);
    if id != "local" && !servers(&app).iter().any(|s| s.id == id) {
        return err(StatusCode::NOT_FOUND, "unknown server");
    }
    guard_switch(&app, &id, on);
    Json(json!({ "ok": true })).into_response()
}

fn guard_switch(app: &App, id: &str, on: bool) {
    set_guard(app, id, on);
    app.db.set(&format!("fw_guard_note_{}", id), "");
    if on {
        guard_watch()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                id.to_string(),
                GuardWatch {
                    seen_on: 0,
                    tunnels_up: tunnels_up_of(id),
                },
            );
        guard_fresh()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_string());
    }
}

/// { on }: the guard of every server at once (the panel's own included)
async fn guard_all(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    let on = b["on"].as_bool().unwrap_or(false);
    let ids: Vec<String> = std::iter::once("local".to_string())
        .chain(servers(&app).into_iter().map(|s| s.id))
        .collect();
    for id in &ids {
        guard_switch(&app, id, on);
    }
    Json(json!({ "ok": true, "servers": ids.len() })).into_response()
}

/// the guard of every server, for the panel page: {id: {want, note, guard, active, ufw}}
async fn guard_list(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    let sn = seen().lock().unwrap_or_else(|e| e.into_inner()).clone();
    let local_fw = tokio::task::spawn_blocking(crate::fw::report)
        .await
        .unwrap_or_default();
    let mut out = serde_json::Map::new();
    let mut add = |id: &str, name: &str, fw: &Value, version: &str| {
        out.insert(id.to_string(), json!({
            "name": name, "want": guard_wanted(&app, id), "note": app.db.get(&format!("fw_guard_note_{}", id)),
            "guard": fw["guard"], "active": fw["active"], "ufw": fw["ufw"], "version": version, "ports": fw["ports"],
            // an agent older than 3.38.0 reports no guard: it cannot do it yet
            "knows": fw.get("guard").is_some(),
        }));
    };
    add("local", &local_name(&app), &local_fw, crate::VERSION);
    for s in servers(&app) {
        let x = sn.get(&s.id);
        add(
            &s.id,
            &s.name,
            x.map(|x| &x.fw).unwrap_or(&Value::Null),
            x.map(|x| x.version.as_str()).unwrap_or(""),
        );
    }
    Json(Value::Object(out)).into_response()
}

async fn server_add(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "nodes");
    let edit = servers_edit();
    let mut list = servers(&app);
    let name = b["name"].as_str().unwrap_or("").trim().to_string();
    let addr = match host_field("the address", b["addr"].as_str().unwrap_or("")) {
        Ok(a) => a,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    let s = TServer {
        id: format!("t{}", rand_token(7).to_lowercase()),
        name: if name.is_empty() {
            format!("server-{}", list.len() + 1)
        } else {
            name
        },
        token: rand_token(40),
        addr,
        loc: clean_loc(b["loc"].as_str().unwrap_or("")),
        created: now(),
        ..Default::default()
    };
    list.push(s.clone());
    save_servers(&app, &list);
    drop(edit);
    crate::servers::panel_pin(&app).await;
    Json(json!({ "ok": true, "id": s.id, "token": s.token, "name": s.name, "panel": crate::servers::panel_url(&app), "repo": crate::admin::repo(), "pin": crate::servers::panel_pin_word() })).into_response()
}

async fn server_edit(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    if id == "local" {
        if let Some(a) = b["addr"].as_str() {
            match host_field("the address", a) {
                Ok(a) => app.db.set("tun_local_addr", &a),
                Err(e) => return err(StatusCode::BAD_REQUEST, &e),
            }
        }
        if let Some(l) = b["loc"].as_str() {
            app.db.set("tun_local_loc", &clean_loc(l));
        }
        return Json(json!({ "ok": true })).into_response();
    }
    let edit = servers_edit();
    let mut list = servers(&app);
    let Some(s) = list.iter_mut().find(|s| s.id == id) else {
        return err(StatusCode::NOT_FOUND, "server not found");
    };
    if let Some(n) = b["name"].as_str() {
        if !n.trim().is_empty() {
            s.name = n.trim().to_string();
        }
    }
    if let Some(a) = b["addr"].as_str() {
        match host_field("the address", a) {
            Ok(a) => s.addr = a,
            Err(e) => return err(StatusCode::BAD_REQUEST, &e),
        }
    }
    if let Some(l) = b["loc"].as_str() {
        s.loc = clean_loc(l);
    }
    let token = if b["new_token"].as_bool().unwrap_or(false) {
        s.token = rand_token(40);
        Some(s.token.clone())
    } else {
        None
    };
    save_servers(&app, &list);
    drop(edit);
    crate::servers::panel_pin(&app).await;
    Json(json!({ "ok": true, "token": token, "panel": crate::servers::panel_url(&app), "repo": crate::admin::repo(), "pin": crate::servers::panel_pin_word() })).into_response()
}

/// Services the admin asked to stop on a server because they hold ports Kanki DNS or Xray need there
/// (sent with the server's next report; the server checks each one again before it stops it).
fn frees() -> &'static Mutex<HashMap<String, Vec<String>>> {
    static S: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Servers asked to try SSL again at once (sent with their next report)
fn ssl_retries() -> &'static Mutex<std::collections::HashSet<String>> {
    static S: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// Firewall rules the admin asked to close on a server (open in ufw, nothing uses them)
fn fw_closes() -> &'static Mutex<HashMap<String, Vec<String>>> {
    static S: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// GET /api/tunnels/servers/:id/health: what the server's agent said last: when, its version, each tunnel
/// (links, error), the firewall and the machine, and what needs a look
async fn server_health(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    let Some(srv) = servers(&app).into_iter().find(|s| s.id == id) else {
        return err(StatusCode::NOT_FOUND, "unknown server");
    };
    let sn = seen().lock().unwrap_or_else(|e| e.into_inner());
    let Some(x) = sn.get(&id) else {
        return Json(json!({ "online": false, "seen": false, "issues": ["the agent never reported: run the server's command"] })).into_response();
    };
    let age = now() - x.at;
    // the controller's tunnels through this server, as the controller judges them
    let snap = crate::tunnelapi::snapshot();
    let tl: Vec<Value> = snap
        .routes
        .iter()
        .filter(|r| r.entry == id || r.exit == id)
        .map(|r| json!({ "id": r.id, "name": r.name, "role": if r.entry == id { "entry" } else { "exit" }, "up": r.up, "enabled": r.enabled, "transport": r.transport, "ping": r.judged.window.map(|w| w.ping) }))
        .collect();
    let mut issues: Vec<String> = vec![];
    if age > 60 {
        issues.push(format!("no report for {} s", age));
    }
    for t in tl
        .iter()
        .filter(|t| t["enabled"].as_bool() == Some(true) && t["up"].as_bool() == Some(false))
    {
        issues.push(format!("tunnel {}: down", t["name"].as_str().unwrap_or("")));
    }
    if !x.version.is_empty() && crate::servers::ver_lt(&x.version, crate::VERSION) {
        issues.push(format!(
            "agent v{} is older than the panel (v{})",
            x.version,
            crate::VERSION
        ));
    }
    Json(json!({
        "online": age <= 60, "seen": true, "age": age, "version": x.version, "ip": x.ip, "loc": srv.loc,
        "tunnels": tl, "fw": x.fw, "stats": x.stats, "issues": issues,
    }))
    .into_response()
}

/// Runs `f` off the async workers; a task that could not finish is logged
async fn blocking<F: FnOnce() + Send + 'static>(what: &str, f: F) {
    if let Err(e) = tokio::task::spawn_blocking(f).await {
        eprintln!("{}: {}", what, e);
    }
}

/// "Try SSL again": the server forgets the waits after earlier certbot failures (every SSL of that server)
pub(crate) fn ask_ssl_retry(id: &str) {
    ssl_retries()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id.to_string());
}

async fn server_ssl_retry(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    if id == "local" {
        blocking("certificate retry", crate::certbot::retry_now).await;
        return Json(json!({ "ok": true })).into_response();
    }
    if !servers(&app).iter().any(|s| s.id == id) {
        return err(StatusCode::NOT_FOUND, "unknown server");
    }
    ask_ssl_retry(&id);
    Json(json!({ "ok": true })).into_response()
}

/// The firewall of a server: { owners: { tunnels: [...], dns: [...] }, unused: ["8443/tcp"] }
async fn server_fw(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    let v = if id == "local" {
        tokio::task::spawn_blocking(crate::fw::report)
            .await
            .unwrap_or_default()
    } else {
        seen()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .map(|x| x.fw.clone())
            .unwrap_or(Value::Null)
    };
    Json(v).into_response()
}

/// { rules: ["8443/tcp"] }: close firewall ports nothing uses (the server checks each one again)
async fn server_fw_close(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    let rules: Vec<String> = b["rules"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str())
        .filter(|r| crate::fw::valid_rule(r))
        .map(|r| r.to_string())
        .collect();
    if rules.is_empty() {
        return err(StatusCode::BAD_REQUEST, "no port to close");
    }
    if id == "local" {
        blocking("firewall close", move || crate::fw::close_unused(&rules)).await;
        return Json(json!({ "ok": true })).into_response();
    }
    if !servers(&app).iter().any(|s| s.id == id) {
        return err(StatusCode::NOT_FOUND, "unknown server");
    }
    fw_closes()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, rules);
    Json(json!({ "ok": true })).into_response()
}

/// { units: ["caddy.service"] } (Health › Free the ports)
async fn server_free_ports(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    if id == "local" {
        // on the panel's own server a web server usually fronts the panel itself
        return err(
            StatusCode::BAD_REQUEST,
            "on the panel's own server stop it by hand (systemctl disable --now <service>)",
        );
    }
    if !servers(&app).iter().any(|s| s.id == id) {
        return err(StatusCode::NOT_FOUND, "unknown server");
    }
    let units: Vec<String> = b["units"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|u| u.as_str())
        .filter(|u| {
            u.ends_with(".service")
                && !u.starts_with("kanki")
                && u.len() < 100
                && u.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"@._-".contains(&c))
        })
        .map(|u| u.to_string())
        .collect();
    if units.is_empty() {
        return err(StatusCode::BAD_REQUEST, "no service to stop");
    }
    frees()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, units);
    Json(json!({ "ok": true })).into_response()
}

async fn server_del(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    let st = step(&app, &id, "server", "");
    match delete_server(&app, &id, false) {
        Ok(()) => {
            Json(json!({ "ok": true, "removal": track("server", &st.name.clone(), vec![st]) }))
                .into_response()
        }
        Err((code, e)) => err(code, &e),
    }
}

/// Removes an agent server from the panel. Its agent sees it is gone, removes what Kanki installed
/// (Xray, subscription listener), closes the firewall ports it opened and uninstalls itself. Refused while
/// tunnels of the controller still use it, unless `with_tunnels` (a dead server purged: its tunnels stay on the
/// controller, the admin deletes them there).
pub(crate) fn delete_server(
    app: &App,
    id: &str,
    with_tunnels: bool,
) -> Result<(), (StatusCode, String)> {
    if id == "local" {
        return Err((
            StatusCode::BAD_REQUEST,
            "the panel server cannot be removed".into(),
        ));
    }
    let used: Vec<String> = crate::tunnelapi::tunnels()
        .into_iter()
        .filter(|t| t.entry == id || t.exit == id)
        .map(|t| t.name)
        .collect();
    if !used.is_empty() && !with_tunnels {
        return Err((
            StatusCode::CONFLICT,
            format!("delete its tunnels first: {}", used.join(", ")),
        ));
    }
    let s_edit = servers_edit();
    let mut list = servers(app);
    let Some(token) = list.iter().find(|s| s.id == id).map(|s| s.token.clone()) else {
        return Err((StatusCode::NOT_FOUND, "unknown server".into()));
    };
    list.retain(|s| s.id != id);
    save_servers(app, &list);
    drop(s_edit);
    mark_removed(app, id, &token);
    // what the panel kept in memory about it goes too
    let gone = |m: &Mutex<HashMap<String, Vec<String>>>| {
        m.lock().unwrap_or_else(|e| e.into_inner()).remove(id)
    };
    gone(frees());
    gone(fw_closes());
    agent_logs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id);
    ssl_retries()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id);
    guard_watch()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id);
    guard_fresh()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id);
    crate::xray::panel::forget_server(app, id);
    crate::access::forget_agent(app, id);
    crate::subiran::forget_server(app, id);
    crate::exitgeo::forget(
        app,
        &[crate::exitgeo::srv_key(id), crate::exitgeo::xray_key(id)],
    );
    seen().lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    Ok(())
}

/// Server `id` signs its reports from now on: unsigned ones are refused for it
fn mark_signed(app: &App, id: &str) {
    let _edit = servers_edit();
    let mut list = servers(app);
    if let Some(x) = list.iter_mut().find(|x| x.id == id && !x.signed) {
        x.signed = true;
        save_servers(app, &list);
        eprintln!(
            "server {}: its agent signs its reports, unsigned ones are refused from now on",
            id
        );
    }
}

/// The path a server agent signs its report for (the same behind any proxy or CDN)
pub const REPORT_PATH: &str = "/tunnel/agent";

/// Public: a server agent reports (version, firewall, listeners, Xray, stats) and gets what it should run. The report is signed with
/// the server's token (3.65, `sign`); an agent from before sends the bare token in the body, which is
/// taken only until that server has once sent a signed report.
async fn agent_report(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Response {
    let Ok(b) = serde_json::from_slice::<Value>(&raw) else {
        return err(StatusCode::BAD_REQUEST, "send a JSON report");
    };
    let id = b["id"].as_str().unwrap_or("").to_string();
    let token = b["token"].as_str().unwrap_or("").to_string();
    let Some(s) = servers(&app).into_iter().find(|s| s.id == id) else {
        // removed here: the agent stops its tunnels and uninstalls. Unknown (never added here): it is
        // told nothing that makes it remove anything
        if was_removed(&app, &id) {
            // 3.85: only the removed server itself moves its removal on (anyone who knew its id could mark it
            // done, and the panel stopped waiting for a server that never uninstalled): signed with its old
            // token, or the old token sent. Removals from before the panel kept tokens have none to check
            let Some(tok) = removed_token(&app, &id) else {
                note_gone(&id);
                return (StatusCode::GONE, "this server is not in the panel any more")
                    .into_response();
            };
            if crate::sign::is_signed(&h) {
                if let Err(r) = crate::sign::verify(&tok, &h, "POST", REPORT_PATH, &raw, now()) {
                    return err(StatusCode::UNAUTHORIZED, r.text());
                }
                note_gone(&id);
                // 3.69: signed with its old token (the agent only trusts a signed «gone» then)
                return signed_answer(
                    &tok,
                    &h,
                    StatusCode::GONE,
                    &[],
                    b"this server is not in the panel any more".to_vec(),
                );
            }
            if token.is_empty() || !util::ct_eq(&token, &tok) {
                return err(StatusCode::FORBIDDEN, "wrong token");
            }
            note_gone(&id);
            return (StatusCode::GONE, "this server is not in the panel any more").into_response();
        }
        return (
            StatusCode::NOT_FOUND,
            "this panel does not know this server",
        )
            .into_response();
    };
    if crate::sign::is_signed(&h) {
        if let Err(r) = crate::sign::verify(&s.token, &h, "POST", REPORT_PATH, &raw, now()) {
            return err(StatusCode::UNAUTHORIZED, r.text());
        }
        if !s.signed {
            mark_signed(&app, &id);
        }
    } else if s.signed {
        return err(
            StatusCode::UNAUTHORIZED,
            crate::sign::Refusal::Unsigned.text(),
        );
    } else if token.is_empty() || !util::ct_eq(&token, &s.token) {
        return err(StatusCode::FORBIDDEN, "wrong token");
    }
    note_report(&id, b["xray"]["active"].as_bool() == Some(true));
    crate::srvtraffic::note(&app, &format!("a:{id}"), &b["stats"]["net"]);
    if b["logs"].is_array() {
        agent_logs()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone(), b["logs"].clone());
    }
    // through the panel's CDN domain the address is a CDN edge's, not the server's: the last real one stays
    let via_cdn = crate::cdn::came_through(&app, &h);
    let fresh_ip = if via_cdn {
        String::new()
    } else {
        util::client_ip(&h)
    };
    {
        let mut sn = seen().lock().unwrap_or_else(|e| e.into_inner());
        let prev = sn.get(&id).map(|x| x.ip.clone()).unwrap_or_default();
        let ip = if via_cdn {
            prev
        } else {
            sticky_ip(&prev, &fresh_ip)
        };
        sn.insert(
            id.clone(),
            Seen {
                at: now(),
                version: b["version"].as_str().unwrap_or("").to_string(),
                ip,
                fw: b["fw"].clone(),
                listen: b["listen"].clone(),
                setup: b["setup"].clone(),
                stats: b["stats"].clone(),
            },
        );
    }
    let ver = b["version"].as_str().unwrap_or("");
    let until = app
        .db
        .get("tun_update_until")
        .parse::<i64>()
        .unwrap_or(0)
        .max(update_one_until(&app, &id));
    let update = now() < until && !ver.is_empty() && ver != crate::VERSION;
    crate::subiran::ingest(&app, &id, &b["subsrv"]);
    crate::xray::panel::ingest(&app, &id, &b["xray"]);
    let xray_force = crate::xray::panel::take_repair(&id);
    let xray = match crate::xray::panel::cfg_for(&app, &id) {
        Some((_, v))
            if !xray_force
                && b["xray_ver"].as_str() == Some(v.as_str())
                && b["xray"]["active"].as_bool() == Some(true) =>
        {
            json!({ "mode": "keep" })
        }
        Some((c, v)) => json!({ "mode": "set", "ver": v, "cfg": c, "force": xray_force }),
        None => json!({ "mode": "off" }),
    };
    let subsrv = crate::subiran::cfg_for(&app, &id);
    // services to stop for our ports (asked in Health)
    let free = frees()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id)
        .unwrap_or_default();
    let ssl_retry = ssl_retries()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id);
    let fw_close = fw_closes()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id)
        .unwrap_or_default();
    let (fw_guard, fw_confirm) = guard_answer(&app, &id, &b["fw"]["guard"]);
    let fw_fresh = guard_fresh()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id);
    // the VPN part of this machine, when the admin asked for it (sent until the agent says it started)
    let setup = crate::servers::setup_for(&app, &s, &b["setup"]);
    let (xray_block, xray_drop) = (
        crate::xray::panel::shut_on(&id),
        crate::xray::panel::ip_blocks(&id),
    );
    // "tunnels": [] stops the tunnels an agent from before 4.0 still runs (they moved to kanki-tunnel)
    signed_json(
        &s.token,
        &h,
        StatusCode::OK,
        &json!({ "tunnels": [], "update": update, "xray": xray, "xray_block": xray_block, "xray_drop": xray_drop, "subsrv": subsrv, "free": free, "ssl_retry": ssl_retry, "fw_close": fw_close, "fw_guard": fw_guard, "fw_confirm": fw_confirm, "fw_fresh": fw_fresh, "setup": setup, "kt": ktupdate::wanted(&app), "panel": crate::servers::panel_url(&app), "panel_alt": crate::cdn::url(&app).into_iter().collect::<Vec<_>>() }),
    )
}

/// The panel's own binary for a tunnel agent that was asked to update (same file everywhere)
pub const BINARY_PATH: &str = "/tunnel/binary";

async fn agent_binary(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Response {
    let Ok(b) = serde_json::from_slice::<Value>(&raw) else {
        return err(StatusCode::BAD_REQUEST, "send JSON");
    };
    let s = match agent_dl_auth(&app, &h, BINARY_PATH, &raw, &b) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let id = s.id.clone();
    if now()
        >= app
            .db
            .get("tun_update_until")
            .parse::<i64>()
            .unwrap_or(0)
            .max(update_one_until(&app, &id))
    {
        return err(StatusCode::CONFLICT, "no update was requested");
    }
    if b["arch"].as_str().unwrap_or("") != std::env::consts::ARCH {
        return err(
            StatusCode::CONFLICT,
            "this server has a different CPU type than the panel; update it by hand",
        );
    }
    let Ok(path) = crate::util::exe_path() else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "no binary");
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "cannot read the binary");
    };
    let sum = crate::release::sha256_hex(&bytes);
    // 3.69: the release signature goes along (the agent checks it with its own built-in key); the panel checks
    // first that it is the signature of this very file, so a stale one is not handed out
    let sig = crate::release::own_signature_for(&bytes);
    let Some(sig) = sig else {
        return err(StatusCode::CONFLICT, "this panel's program has no release signature (installed by hand): update the panel first, then the servers");
    };
    signed_answer(
        &s.token,
        &h,
        StatusCode::OK,
        &[
            ("x-sha256", sum),
            ("x-minisig", crate::util::b64(sig.as_bytes())),
        ],
        bytes,
    )
}

/// kanki-tunnel's program for an agent whose machine runs another one, during an update (`ktupdate`)
async fn agent_kt_binary(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Response {
    let Ok(b) = serde_json::from_slice::<Value>(&raw) else {
        return err(StatusCode::BAD_REQUEST, "send JSON");
    };
    let s = match agent_dl_auth(&app, &h, ktupdate::KT_PATH, &raw, &b) {
        Ok(s) => s,
        Err(r) => return r,
    };
    if b["arch"].as_str().unwrap_or("") != ktupdate::ARCH {
        return err(
            StatusCode::CONFLICT,
            "kanki-tunnel is published for x86_64 only; update it by hand",
        );
    }
    let (bytes, sum) = match ktupdate::program(&app) {
        Ok(x) => x,
        Err(e) => return err(StatusCode::CONFLICT, &e),
    };
    signed_answer(&s.token, &h, StatusCode::OK, &[("x-sha256", sum)], bytes)
}

/// One click: updates every node, asks every tunnel-only server to update from the panel, then the
/// panel itself. A machine that is both a node and a tunnel server is updated once (through its node).
async fn update_all(State(app): St, h: HeaderMap) -> Response {
    // it updates the panel itself too: a login session, like Update › apply (an API token cannot)
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    Json(run_update_all(&app, |_| {}).await).into_response()
}

/// 3.85: the host of a node's address: its name, an IPv4, or an IPv6 without its brackets (`[::1]:8443` was cut
/// at its first ':')
fn addr_host(address: &str) -> String {
    let rest = address
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let hostport = rest.split('/').next().unwrap_or("");
    let host = match hostport.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => hostport.split(':').next().unwrap_or(""),
    };
    host.to_lowercase()
}

/// the addresses of a node's host, looked up in at most 5 s (an IP is itself)
async fn host_ips(host: &str) -> Vec<String> {
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return vec![ip.to_string()];
    }
    match tokio::time::timeout(
        Duration::from_secs(5),
        tokio::net::lookup_host((host, 443u16)),
    )
    .await
    {
        Ok(Ok(it)) => it.map(|a| a.ip().to_string()).collect(),
        Ok(Err(e)) => {
            eprintln!("update all: {}: {}", host, e);
            vec![]
        }
        Err(_) => {
            eprintln!("update all: {}: no answer from DNS in 5 s", host);
            vec![]
        }
    }
}

/// "Update all": the nodes, the tunnel servers (they take the panel's binary), then the panel itself.
/// Used by the button and by the nightly automatic update. `before_panel` gets the result so far right before the
/// panel updates itself (the update restarts it: what is not kept by then is never kept).
pub(crate) async fn run_update_all(app: &Arc<App>, before_panel: impl FnOnce(&Value)) -> Value {
    let app = app.clone();
    // kanki-tunnel: the latest release for the agents (each machine that runs it takes it when its program differs)
    // and for this server's own controller and agent, before the panel restarts itself below
    let tunnel = match ktupdate::fetch(&app).await {
        Ok(_) => {
            ktupdate::open_window(&app);
            ktupdate::install_here(&app).await
        }
        Err(e) => {
            eprintln!("update all: {}", e);
            json!({ "ok": false, "error": e })
        }
    };
    let latest = crate::admin::latest_version(&app).await.unwrap_or_default();
    let target = if latest.is_empty() {
        crate::VERSION.to_string()
    } else {
        latest.clone()
    };
    let panel_old = !latest.is_empty() && crate::admin::newer(&latest, crate::VERSION);
    let seen_now = seen().lock().unwrap_or_else(|e| e.into_inner()).clone();
    let srv = servers(&app);
    let mut covered: HashSet<String> = HashSet::new();
    // node id -> the tunnel servers of the same machine (when its own update fails, their agent takes over)
    let mut machine: HashMap<String, Vec<String>> = HashMap::new();
    let mut jobs = vec![];
    // every node, a relay whose VPN serves nobody too (it runs the same program)
    for n in app.db.nodes().into_iter().filter(|n| n.id != "local") {
        let host = addr_host(&n.address);
        let ips = host_ips(&host).await;
        for s in srv.iter() {
            let ip = seen_now
                .get(&s.id)
                .map(|x| x.ip.clone())
                .unwrap_or_default();
            if s.node == n.id
                || s.addr.trim().to_lowercase() == host
                || (!ip.is_empty() && ips.contains(&ip))
            {
                covered.insert(s.id.clone());
                machine.entry(n.id.clone()).or_default().push(s.id.clone());
            }
        }
        let cur = serde_json::from_str::<Value>(&n.info)
            .ok()
            .and_then(|v| v["version"].as_str().map(|x| x.to_string()))
            .unwrap_or_default();
        // 3.85: by version order: one already newer than the target is not taken back
        if !cur.is_empty() && !crate::servers::ver_lt(&cur, &target) {
            continue;
        }
        let a = app.clone();
        jobs.push(tokio::spawn(async move {
            let r = crate::sync::remote_post(&a, &n, "/agent/update").await;
            let ok = r
                .as_ref()
                .map(|v| v["ok"].as_bool().unwrap_or(false))
                .unwrap_or(false);
            let e = r
                .as_ref()
                .and_then(|v| v["error"].as_str().map(|x| x.to_string()))
                .unwrap_or_default();
            (
                ok.then(|| n.clone()),
                n.id.clone(),
                json!({ "name": n.name, "ok": ok, "error": e }),
            )
        }));
    }
    let mut nodes_out = vec![];
    let mut restarting = vec![];
    for j in jobs {
        if let Ok((n, nid, v)) = j.await {
            // the node takes its update from GitHub; where GitHub cannot be reached (often inside Iran) it
            // fails, and the tunnel agent of the same machine takes the panel's own program instead
            // (the node restarts onto it with the agent: they run the same file)
            if n.is_none() {
                for sid in machine.get(&nid).into_iter().flatten() {
                    covered.remove(sid);
                }
            }
            nodes_out.push(v);
            restarting.extend(n);
        }
    }
    // tunnel-only servers: agents from v2.7.0 on update themselves from the panel; older ones need the command once
    let mut flagged: Vec<String> = vec![];
    let mut manual: Vec<String> = vec![];
    for s in srv.iter().filter(|s| !covered.contains(&s.id)) {
        let Some(x) = seen_now.get(&s.id) else {
            continue;
        };
        if now() - x.at >= 20
            || x.version.is_empty()
            || !crate::servers::ver_lt(&x.version, &target)
        {
            continue;
        }
        // the agent code that updates itself from the panel exists since 2.7.0
        if crate::admin::newer("2.7.0", &x.version) {
            manual.push(s.name.clone());
        } else {
            flagged.push(s.name.clone());
        }
    }
    if !flagged.is_empty() {
        app.db.set("tun_update_until", &(now() + 900).to_string());
    }
    crate::sync::refresh_after_update(&app, restarting, &target);
    let mut panel_msg = json!("current");
    let covered_names: Vec<String> = srv
        .iter()
        .filter(|s| covered.contains(&s.id))
        .map(|s| s.name.clone())
        .collect();
    if panel_old {
        before_panel(
            &json!({ "ok": true, "latest": latest, "panel": "updating", "nodes": nodes_out, "agents": flagged, "manual": manual, "also_nodes": covered_names, "tunnel": tunnel }),
        );
        panel_msg = match crate::admin::self_update(&app).await {
            Ok(v) => json!(format!("updating to {}", v)),
            Err(e) => json!(format!("failed: {}", e)),
        };
    }
    json!({ "ok": true, "latest": latest, "panel": panel_msg, "nodes": nodes_out, "agents": flagged, "manual": manual, "also_nodes": covered_names, "tunnel": tunnel })
}

// ------------------------------------------------------------------ automatic update every night at 03:30 (Tehran)

/// Tehran is UTC+3:30 all year (no summer time since 2022): 03:30 there is 00:00 UTC.
const TEHRAN_OFFSET: i64 = 3 * 3600 + 1800;

/// (day number, minute of the day) in Tehran time
fn tehran_now() -> (i64, i64) {
    let t = now() + TEHRAN_OFFSET;
    (t / 86400, (t % 86400) / 60)
}

/// the next 03:30 Tehran time, as a unix timestamp
fn next_run_ts() -> i64 {
    let t = now() + TEHRAN_OFFSET;
    let mut run = (t / 86400) * 86400 + 210 * 60;
    if run <= t {
        run += 86400;
    }
    run - TEHRAN_OFFSET
}

/// Checks once a minute; between 03:30 and 04:00 Tehran time, once a day, runs "Update all" when the
/// switch is on. Components already on the newest version are left alone.
pub async fn auto_update_loop(app: Arc<App>) {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        // 3.69: nothing updates by itself in a build without the release signing key
        if crate::migrate::frozen()
            || app.db.get("auto_update") != "1"
            || !crate::release::signing_active()
        {
            continue;
        }
        let (day, minute) = tehran_now();
        if !(210..240).contains(&minute) || app.db.get("auto_update_day") == day.to_string() {
            continue;
        }
        // marked first: the panel restarts itself during the update and must not run it twice
        app.db.set("auto_update_day", &day.to_string());
        let latest = crate::admin::latest_version(&app).await.unwrap_or_default();
        let msg = if latest.is_empty() {
            "GitHub could not be reached; nothing was updated".to_string()
        } else {
            // 3.85: kept before the panel updates itself too (it restarts then, and the night's result was lost)
            let a2 = app.clone();
            let r =
                run_update_all(&app, |r| note_auto_update(&a2, &update_summary(&latest, r))).await;
            update_summary(&latest, &r)
        };
        note_auto_update(&app, &msg);
    }
}

/// one line of what the nightly update did
fn update_summary(latest: &str, r: &Value) -> String {
    let nodes = r["nodes"].as_array().map(|a| a.len()).unwrap_or(0);
    let agents = r["agents"].as_array().map(|a| a.len()).unwrap_or(0);
    let kt = if r["tunnel"]["ok"].as_bool() == Some(true) {
        format!(
            "kanki-tunnel here {}",
            r["tunnel"]["done"].as_str().unwrap_or("")
        )
    } else {
        format!(
            "kanki-tunnel: {}",
            r["tunnel"]["error"].as_str().unwrap_or("not checked")
        )
    };
    format!(
        "v{}: panel {}, {} node(s), {} tunnel server(s), {}",
        latest,
        r["panel"].as_str().unwrap_or(""),
        nodes,
        agents,
        kt
    )
}

fn note_auto_update(app: &App, msg: &str) {
    eprintln!("automatic update: {}", msg);
    app.db.set(
        "auto_update_last",
        &json!({ "ts": now(), "msg": msg }).to_string(),
    );
}

async fn auto_update_get(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "admin");
    let last: Value = serde_json::from_str(&app.db.get("auto_update_last")).unwrap_or(Value::Null);
    let signed = crate::release::signing_active();
    Json(json!({ "on": signed && app.db.get("auto_update") == "1", "signed": signed, "next": next_run_ts(), "last": last })).into_response()
}

async fn auto_update_put(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "admin");
    let on = b["on"].as_bool().unwrap_or(false);
    // 3.69: off until signed updates are active in this build (an unsigned file would run as root every night)
    if on && !crate::release::signing_active() {
        return err(StatusCode::CONFLICT, "automatic update needs a build with the release signing key (signed updates): update by hand for now");
    }
    app.db.set("auto_update", if on { "1" } else { "" });
    Json(json!({ "ok": true, "on": on, "next": next_run_ts() })).into_response()
}

#[cfg(test)]
mod auto_update_tests {
    /// A build without the release key (every test build) keeps the automatic update off, even when asked
    #[tokio::test]
    async fn automatic_update_stays_off_without_signed_updates() {
        use tower::ServiceExt;
        assert!(!crate::release::signing_active());
        let app = crate::test_app();
        app.db.set("auto_update", "1");
        let t = crate::auth::test_session(&app);
        let call = |m: &str, body: &str| {
            let (app, t) = (app.clone(), t.clone());
            let r = axum::http::Request::builder()
                .method(m)
                .uri("/api/auto-update")
                .header("authorization", format!("Bearer {}", t))
                .header("content-type", "application/json")
                .header("x-forwarded-for", "203.0.113.70")
                .body(axum::body::Body::from(body.to_string()))
                .unwrap();
            async move {
                let res = crate::api::master_router(app).oneshot(r).await.unwrap();
                let st = res.status();
                let b = axum::body::to_bytes(res.into_body(), 1 << 16)
                    .await
                    .unwrap();
                (
                    st,
                    serde_json::from_slice::<serde_json::Value>(&b).unwrap_or_default(),
                )
            }
        };
        let (st, v) = call("GET", "").await;
        assert_eq!(
            (st.as_u16(), v["on"].as_bool(), v["signed"].as_bool()),
            (200, Some(false), Some(false))
        );
        let (st, _) = call("PUT", r#"{"on":true}"#).await;
        assert_eq!(st.as_u16(), 409);
        // a self update refuses before it downloads anything
        app.db.set("auto_update", "");
        assert!(crate::admin::self_update(&app)
            .await
            .unwrap_err()
            .contains("signing key"));
    }

    #[test]
    fn next_run_is_0330_tehran_within_a_day() {
        let n = super::next_run_ts();
        let now = crate::util::now();
        // 03:30 Tehran (UTC+3:30) is midnight UTC
        assert_eq!(n % 86400, 0);
        assert!(n > now && n <= now + 86400);
        let (_, minute) = super::tehran_now();
        assert!((0..1440).contains(&minute));
    }
}

/// One server's part of a removal: "tunnel" (it stops the tunnel and closes its ports), "server"
/// (its agent removes everything Kanki installed and uninstalls itself) or "node" (the VPN part:
/// its services, their ports and its agent). state: wait, done; a server not heard from is shown "off".
#[derive(Serialize, Clone, Debug)]
pub(crate) struct Step {
    pub server: String,
    pub name: String,
    pub what: String,
    pub tunnel: String,
    pub state: String,
    /// the last time the server was heard from (0 = never)
    ping: i64,
    gone: u32,
}

#[derive(Serialize, Clone, Debug)]
pub(crate) struct Removal {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub at: i64,
    pub steps: Vec<Step>,
}

fn removals() -> &'static Mutex<HashMap<String, Removal>> {
    static R: OnceLock<Mutex<HashMap<String, Removal>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A server's name and when it was last heard from, for a step
pub(crate) fn step(app: &App, server: &str, what: &str, tunnel: &str) -> Step {
    let name = if server == "local" {
        local_name(app)
    } else {
        servers(app)
            .into_iter()
            .find(|s| s.id == server)
            .map(|s| s.name)
            .unwrap_or_else(|| server.to_string())
    };
    let ping = seen()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(server)
        .map(|x| x.at)
        .unwrap_or(0);
    // the panel server stops its own Xray / DNS right away
    let state = if server == "local" && what == "xray" {
        "done"
    } else {
        "wait"
    };
    Step {
        server: server.into(),
        name,
        what: what.into(),
        tunnel: tunnel.into(),
        state: state.into(),
        ping,
        gone: 0,
    }
}

/// A step whose server is not a tunnel server (a VPN node): the caller sets its state
pub(crate) fn node_step(id: &str, name: &str) -> Step {
    Step {
        server: format!("node:{}", id),
        name: name.into(),
        what: "node".into(),
        tunnel: String::new(),
        state: "wait".into(),
        ping: now(),
        gone: 0,
    }
}

/// Starts following a removal; the id is given to the admin page, which asks how far it got
pub(crate) fn track(kind: &str, name: &str, steps: Vec<Step>) -> String {
    let id = rand_token(12);
    let mut r = removals().lock().unwrap_or_else(|e| e.into_inner());
    // an hour is long enough to look at it
    r.retain(|_, x| now() - x.at < 3600);
    r.insert(
        id.clone(),
        Removal {
            id: id.clone(),
            kind: kind.into(),
            name: name.into(),
            at: now(),
            steps,
        },
    );
    id
}

/// A server reported what it runs: Xray, when it stopped, is done
fn note_report(server: &str, xray_on: bool) {
    let mut r = removals().lock().unwrap_or_else(|e| e.into_inner());
    for x in r.values_mut() {
        for s in x.steps.iter_mut().filter(|s| s.server == server) {
            let left = match s.what.as_str() {
                "xray" => xray_on,
                _ => continue,
            };
            s.ping = now();
            if s.state != "done" && !left {
                s.state = "done".into();
            }
        }
    }
}

/// The servers deleted in this panel (id -> when), kept 60 days. Only these are told "gone" (and so
/// uninstall themselves): a server this panel simply does not know (a fresh install in the middle of a
/// move, a restore of an older backup, another panel) is left running.
fn removed_ids(app: &App) -> std::collections::HashMap<String, i64> {
    serde_json::from_str(&app.db.get("tun_removed")).unwrap_or_default()
}

fn mark_removed(app: &App, id: &str, token: &str) {
    let mut m = removed_ids(app);
    m.retain(|_, t| now() - *t < 60 * 86400);
    m.insert(id.to_string(), now());
    app.db.set(
        "tun_removed",
        &serde_json::to_string(&m).unwrap_or_else(|_| "{}".into()),
    );
    // 3.69: its token is kept as long (sealed at rest), so the «gone» answer can be signed: an agent that knows the
    // panel signs uninstalls itself only on a signed one, never on one a man in the middle made up
    let mut t: std::collections::HashMap<String, String> =
        serde_json::from_str(&app.db.get("tun_removed_tok")).unwrap_or_default();
    t.retain(|k, _| m.contains_key(k));
    t.insert(id.to_string(), token.to_string());
    app.db.set(
        "tun_removed_tok",
        &serde_json::to_string(&t).unwrap_or_else(|_| "{}".into()),
    );
}

/// The token a removed server had (to sign the «gone» answer with)
fn removed_token(app: &App, id: &str) -> Option<String> {
    let t: std::collections::HashMap<String, String> =
        serde_json::from_str(&app.db.get("tun_removed_tok")).unwrap_or_default();
    t.get(id).cloned().filter(|x| !x.is_empty())
}

pub(crate) fn was_removed(app: &App, id: &str) -> bool {
    removed_ids(app).contains_key(id)
}

/// A removed server asked again: after three answers its agent removes everything and uninstalls
fn note_gone(server: &str) {
    let mut r = removals().lock().unwrap_or_else(|e| e.into_inner());
    for x in r.values_mut() {
        for s in x
            .steps
            .iter_mut()
            .filter(|s| s.server == server && s.what == "server")
        {
            s.ping = now();
            s.gone += 1;
            if s.gone >= 3 {
                s.state = "done".into();
            }
        }
    }
}

/// Sets the state of a node's step in every removal that waits on it
pub(crate) fn note_node(id: &str, state: &str) {
    let key = format!("node:{}", id);
    let mut r = removals().lock().unwrap_or_else(|e| e.into_inner());
    for x in r.values_mut() {
        for s in x
            .steps
            .iter_mut()
            .filter(|s| s.server == key && s.state != "done")
        {
            s.state = state.into();
            s.ping = now();
        }
    }
}

/// How far a removal got; a step whose server was not heard from for 30 seconds is "off" (it is done
/// when the server comes back: the tunnel is not in its list any more, a removed server is told so)
pub(crate) fn removal(id: &str) -> Option<Removal> {
    let mut x = removals()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id)
        .cloned()?;
    for s in x.steps.iter_mut() {
        if s.state != "done" && s.what != "node" && now() - s.ping > 30 {
            s.state = "off".into();
        }
    }
    Some(x)
}

async fn removal_get(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    match removal(&id) {
        Some(x) => Json(json!(x)).into_response(),
        None => err(StatusCode::NOT_FOUND, "unknown removal"),
    }
}

#[cfg(test)]
mod removal_tests {
    use super::*;

    fn st(server: &str, what: &str, tunnel: &str) -> Step {
        Step {
            server: server.into(),
            name: server.into(),
            what: what.into(),
            tunnel: tunnel.into(),
            state: "wait".into(),
            ping: now(),
            gone: 0,
        }
    }

    #[test]
    fn steps_finish_as_servers_report() {
        let rid = track(
            "server",
            "x",
            vec![st("rt_a", "server", ""), st("rt_c", "xray", "")],
        );
        note_report("rt_c", true);
        note_gone("rt_a");
        note_gone("rt_a");
        let r = removal(&rid).unwrap();
        assert!(r.steps.iter().all(|s| s.state == "wait"));
        note_report("rt_c", false);
        note_gone("rt_a");
        let r = removal(&rid).unwrap();
        assert!(r.steps.iter().all(|s| s.state == "done"), "{:?}", r.steps);
    }

    #[test]
    fn a_silent_server_shows_off() {
        let mut s = st("rt_off", "tunnel", "t");
        s.ping = now() - 120;
        let rid = track("tunnel", "t", vec![s]);
        assert_eq!(removal(&rid).unwrap().steps[0].state, "off");
    }
}

#[cfg(test)]
mod guard_tests {
    use super::*;

    fn test_app() -> Arc<App> {
        use std::sync::atomic::AtomicI64;
        let dir = std::env::temp_dir().join(format!("kanki-guard-test-{}", rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        Arc::new(App {
            db: crate::db::Db::open(dir.join("kanki.db").to_str().unwrap()),
            env: HashMap::from([("DOMAIN".to_string(), "fi.example.com".to_string())]),
            hy2_allowed: Mutex::new(Default::default()),
            limits: Mutex::new(Default::default()),
            reported: Mutex::new(Default::default()),
            login_fails: Mutex::new(Default::default()),
            sync_lock: tokio::sync::Mutex::new(()),
            bot_alive: AtomicI64::new(0),
            http: reqwest::Client::new(),
            http_insecure: reqwest::Client::new(),
            pin_clients: Mutex::new(Default::default()),
        })
    }

    /// The panel confirms only once the server's VPN part synced after the firewall went on; a server
    /// that stays unreachable gets the switch turned off (and the reason kept)
    #[test]
    fn the_panel_confirms_or_rolls_back() {
        let app = test_app();
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,info,online,last_sync) VALUES('n1','DE','https://de:1','de','t','{}',1,0)", &[]).unwrap();
        save_servers(
            &app,
            &[TServer {
                id: "g1".into(),
                name: "DE".into(),
                node: "n1".into(),
                ..Default::default()
            }],
        );
        // not asked: nothing
        assert_eq!(guard_answer(&app, "g1", &json!({})), (false, false));
        guard_switch(&app, "g1", true);
        assert!(guard_wanted(&app, "g1"));
        // the server has not turned it on yet, then has: asked, not confirmed (too soon)
        assert_eq!(
            guard_answer(&app, "g1", &json!({ "on": false })),
            (true, false)
        );
        let on = json!({ "on": true, "confirmed": false, "since": 1 });
        assert_eq!(guard_answer(&app, "g1", &on), (true, false));
        // settled, but the node did not sync since: still waiting
        guard_watch().lock().unwrap().get_mut("g1").unwrap().seen_on = now() - GUARD_SETTLE - 1;
        assert_eq!(guard_answer(&app, "g1", &on), (true, false));
        // the panel reached the node afterwards: confirmed
        app.db
            .exec("UPDATE nodes SET last_sync=?1 WHERE id='n1'", &[&now()])
            .unwrap();
        assert_eq!(guard_answer(&app, "g1", &on), (true, true));
        // a second run: the node never answers again → given up, the switch off, the reason kept
        guard_switch(&app, "g1", true);
        app.db
            .exec("UPDATE nodes SET online=0 WHERE id='n1'", &[])
            .unwrap();
        assert_eq!(guard_answer(&app, "g1", &on), (true, false));
        guard_watch().lock().unwrap().get_mut("g1").unwrap().seen_on = now() - GUARD_GIVE_UP - 1;
        assert_eq!(guard_answer(&app, "g1", &on), (false, false));
        assert!(!guard_wanted(&app, "g1"));
        assert!(app.db.get("fw_guard_note_g1").contains("could not reach"));
        // the server rolled back by itself: the switch goes off with its reason
        guard_switch(&app, "g1", true);
        assert_eq!(
            guard_answer(
                &app,
                "g1",
                &json!({ "on": false, "note": "rolled back: the panel did not see this server working with the firewall on" })
            ),
            (false, false)
        );
        assert!(
            !guard_wanted(&app, "g1") && app.db.get("fw_guard_note_g1").starts_with("rolled back")
        );
        // the panel's own server has its own switch
        guard_switch(&app, "local", true);
        assert!(guard_wanted(&app, "local"));
    }
}

/// 4.0: the tunnels of the panel's old engine (with their tokens and keys) are not kept: tunnels live on the
/// kanki-tunnel controller now
pub fn forget_old_tunnels(app: &App) {
    if app.db.get("tun_list").is_empty() {
        return;
    }
    match app.db.exec("DELETE FROM settings WHERE k='tun_list'", &[]) {
        Ok(_) => eprintln!(
            "tunnels: the old engine's tunnel list is removed (tunnels live on kanki-tunnel now)"
        ),
        Err(e) => eprintln!("tunnels: the old tunnel list could not be removed: {}", e),
    }
}

/// The panel server's own part of the agent loop: its firewall guard and its "last heard" (every 5 seconds)
pub async fn local_loop(app: Arc<App>) {
    loop {
        seen().lock().unwrap_or_else(|e| e.into_inner()).insert(
            "local".into(),
            Seen {
                at: now(),
                version: crate::VERSION.into(),
                ip: host_of(&app, "local"),
                ..Default::default()
            },
        );
        let g = tokio::task::spawn_blocking(|| crate::fw::report()["guard"].clone())
            .await
            .unwrap_or(Value::Null);
        let (fw_want, fw_confirm) = guard_answer(&app, "local", &g);
        let fw_fresh = guard_fresh()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove("local");
        blocking("firewall guard", move || {
            if fw_fresh {
                crate::fw::guard_reset_note();
            }
            // its state goes out with `fw::report` on the next round
            crate::fw::guard_tick(Some(fw_want), fw_confirm);
        })
        .await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// `tunnelapi::port_entry_at` for an address users were given (`host`: a server's address, its last seen IP or its
/// domain; "" = any route)
pub fn port_entry_at(
    app: &App,
    sid: &str,
    port: u16,
    tcp: bool,
    host: &str,
) -> Option<(String, u16)> {
    let srv = servers(app);
    let is_host = |e: &str| {
        !host.is_empty()
            && (host_of(app, e) == host
                || seen_ip(e).as_deref() == Some(host)
                || srv
                    .iter()
                    .any(|s| s.id == e && s.domain.eq_ignore_ascii_case(host)))
    };
    // 3.58.1: an address that was asked for and carries nothing here gives None, not another Iran server's route
    let asked = !host.is_empty()
        && (crate::tunnelapi::tunnels()
            .iter()
            .any(|t| is_host(&t.entry))
            || srv.iter().any(|s| is_host(&s.id)));
    crate::tunnelapi::port_entry_at(sid, port, tcp, asked, &is_host)
}

/// The address of the first server of the tunnels that end at server `sid`: the Iran entry users connect to
/// ("" = no tunnel ends there)
pub fn entry_host(app: &App, sid: &str) -> String {
    let first = crate::tunnelapi::first_entry(sid);
    if first.is_empty() {
        String::new()
    } else {
        host_of(app, &first)
    }
}
