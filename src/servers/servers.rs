//! Servers: one list, one kind of server.
//!
//! The panel runs on one server ("local"). Every other server is a node of the panel and is added
//! with ONE command, which installs everything a server can do: the VPN (WireGuard, AmneziaWG,
//! Hysteria2: the node agent) and the server agent (tunnels, Xray, Kanki DNS
//! chat). What a server actually runs is then switched on in the panel, nothing more is typed on it.
//!
//! Inside, a server is still two records that run as two services on the machine: a VPN node (the
//! panel calls it) and an agent server (it calls the panel). They are linked here (`TServer.node`)
//! and shown as one. A server made before this version (only one of the two) gets the missing part
//! with one button (`complete`): a node starts the agent next to itself, an agent runs the installer
//! for the VPN part by itself.
//!
//! The VPN ports of every server are different from those of every other server (WireGuard,
//! AmneziaWG and Hysteria2), so one tunnel entry (the Iran server) can carry the ports of
//! all servers at once. A new server gets free ports before it is installed; servers that clash are
//! moved with `fix-ports`; a port a tunnel of the kanki-tunnel controller carries is not moved.
use crate::agents::{self as tp, TServer};
use crate::api::err;
use crate::db::Node;
use crate::guard;
use crate::util::{now, rand_token};
use crate::App;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

type St = State<Arc<App>>;

/// The installer of this very version (the panel serves it, so a server that cannot reach GitHub
/// still gets it, and an agent can install the VPN part without downloading anything)
pub const INSTALL_SH: &str = include_str!("../../install.sh");

/// how long a server's join token works (3.69: 15 minutes, single use; was 6 hours)
pub const JOIN_VALID: i64 = 15 * 60;
/// the token of a VPN install the panel asks the agent for itself: it never leaves the signed channel and the
/// install (packages from slow mirrors) runs before it is used
const SETUP_JOIN_VALID: i64 = 45 * 60;
/// the agent version that can install the VPN part when the panel asks
const SETUP_FROM: &str = "3.9.0";

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/api/servers", get(list).post(add))
        .route("/api/servers/fix-ports", post(fix_ports))
        .route("/api/servers/direct", get(direct_get).put(direct_put))
        .route("/api/servers/:id", delete(remove).put(edit))
        .route("/api/servers/:id/complete", post(complete))
        .route("/api/servers/:id/vpn", post(vpn_switch))
        .route("/api/servers/:id/drop-vpn", post(drop_vpn))
        .route("/api/servers/:id/upkeep", post(upkeep))
        .route("/api/servers/:id/core", post(core_switch))
        .route("/api/servers/:id/ports", post(set_ports))
        .route("/api/servers/:id/role", post(role_set))
        .route("/api/servers/:id/tiers", post(tiers_set))
        .route("/api/servers/:id/cores", post(cores_set))
        .route("/api/servers/:id/command", get(command_again))
        .route("/api/servers/:id/replace", post(replace_machine))
        .route("/api/servers/:id/update", post(update_one))
        // outside /api/: a new server fetches them with its one-time token (no admin session there)
        .route("/dl/install.sh", get(dl_script))
        .route("/dl/kanki-panel", get(dl_bin))
        .route("/dl/kanki-panel.sha256", get(dl_sum))
        .route("/dl/kanki-panel.minisig", get(dl_sig))
}

// ------------------------------------------------------------------ addresses

/// The panel's own address for servers (agents and joining nodes): its domain and HTTPS port. Never
/// the separate subscription domain: that one only serves the subscription pages, so an agent given
/// it could never reach the panel.
pub fn panel_url(app: &App) -> String {
    let domain = app
        .env
        .get("DOMAIN")
        .map(|d| d.trim().to_string())
        .unwrap_or_default();
    if domain.is_empty() {
        return crate::api::origin(app);
    }
    match app
        .env
        .get("HTTPS_PORT")
        .map(|s| s.trim())
        .filter(|p| !p.is_empty() && *p != "443")
    {
        Some(p) => format!("https://{}:{}", domain, p),
        None => format!("https://{}", domain),
    }
}

fn repo() -> String {
    let r = crate::admin::repo();
    if r.is_empty() {
        "kankiturk8770/kanki-panel".into()
    } else {
        r
    }
}

/// (pin, CA-valid, when read) of the panel's own certificate
fn pin_cache() -> &'static std::sync::Mutex<Option<(String, bool, i64)>> {
    static C: std::sync::Mutex<Option<(String, bool, i64)>> = std::sync::Mutex::new(None);
    &C
}

/// 3.69: the public key pin of the panel's certificate as a new server sees it (`pin::probe` of `panel_url`), read
/// again every 10 minutes (a renewal), kept for the join commands. None when it cannot be read: the command then
/// has no pin and the server pins on first contact as before.
pub async fn panel_pin(app: &App) -> Option<(String, bool)> {
    if let Some((p, ca, at)) = pin_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    {
        if now() - at < 600 {
            return Some((p, ca));
        }
    }
    let url = reqwest::Url::parse(&panel_url(app)).ok()?;
    let host = url.host_str()?.to_string();
    let port = url.port_or_known_default()?;
    match crate::pin::probe(&host, port, None).await {
        Ok((p, ca)) => {
            *pin_cache().lock().unwrap_or_else(|e| e.into_inner()) = Some((p.clone(), ca, now()));
            Some((p, ca))
        }
        Err(e) => {
            eprintln!("join: the panel's own certificate could not be read at {}:{} ({}): commands carry no pin", host, port, e);
            None
        }
    }
}

/// `ca:sha256//…` / `self:sha256//…` for KANKI_PANEL_PIN (the last pin read; "" = none)
pub fn panel_pin_word() -> String {
    pin_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|(p, ca, _)| format!("{}:{}", if *ca { "ca" } else { "self" }, p))
        .unwrap_or_default()
}

/// The one command that makes a machine this server: everything installed, joined to the panel.
fn command(app: &App, s: &TServer) -> String {
    let panel = panel_url(app);
    let repo = repo();
    let ports = s
        .ports
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let mut env = format!(
        "KANKI_REPO='{}' KANKI_PANEL='{}' KANKI_TUNNEL='{}:{}'",
        repo, panel, s.id, s.token
    );
    // 3.69: the panel's certificate key, so the new server trusts exactly this panel from its first contact
    let pin = panel_pin_word();
    if !pin.is_empty() {
        env.push_str(&format!(" KANKI_PANEL_PIN='{}'", pin));
    }
    if !s.join.is_empty() {
        env.push_str(&format!(" KANKI_JOIN='{}' KANKI_PORTS='{}'", s.join, ports));
    }
    if !s.domain.is_empty() {
        env.push_str(&format!(
            " KANKI_DOMAIN='{}' KANKI_SSL={}",
            s.domain,
            if s.no_ssl { 0 } else { 1 }
        ));
    }
    // the cores chosen when it was added (an installer from before ignores the extra argument)
    let cores = if s.cores.is_empty() || s.join.is_empty() {
        String::new()
    } else {
        format!(" --cores={}", s.cores.join(","))
    };
    // the installer from the panel first (works where GitHub is filtered), GitHub second
    format!(
        "curl -fsSL '{p}/dl/install.sh' -o /tmp/kanki-install.sh || curl -fsSL 'https://raw.githubusercontent.com/{r}/main/install.sh' -o /tmp/kanki-install.sh; {e} bash /tmp/kanki-install.sh{c}",
        p = panel,
        r = repo,
        e = env,
        c = cores
    )
}

// ------------------------------------------------------------------ ports

/// One VPN port a server uses: (node id, protocol, UDP port)
#[derive(Clone, Debug, PartialEq)]
pub struct Use {
    pub node: String,
    pub proto: &'static str,
    pub port: u16,
}

/// every protocol with a port of its own per server: [WireGuard, AmneziaWG, Hysteria2]
pub const PROTOS: [&str; 3] = ["wg", "awg", "hy2"];

fn num(v: &Value) -> Option<u16> {
    v.as_u64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0)
}

/// The VPN ports of one node, from what it reported
fn node_uses(n: &Node) -> Vec<Use> {
    let i = crate::api::node_info(n);
    let has = |k: &str| i[k].as_str().map(|s| !s.is_empty()).unwrap_or(false);
    let mut v = vec![];
    let mut push = |proto: &'static str, p: Option<u16>| {
        if let Some(port) = p {
            v.push(Use {
                node: n.id.clone(),
                proto,
                port,
            });
        }
    };
    push(
        "wg",
        if has("wg_pub") {
            num(&i["wg_port"])
        } else {
            None
        },
    );
    push(
        "awg",
        if has("awg_pub") {
            num(&i["awg_port"])
        } else {
            None
        },
    );
    push("hy2", num(&i["hy2_port"]));
    v
}

/// Every VPN port of every server; the panel server first, then the others in the order they joined
fn all_uses(app: &App) -> Vec<Use> {
    let mut nodes = app.db.nodes();
    nodes.sort_by_key(|n| n.id != "local");
    nodes.iter().flat_map(node_uses).collect()
}

/// The clashes: one server with the same UDP port for two of its cores (3.58.1: the same port on two different
/// servers is no clash, each server is its own machine and a tunnel can bring any port to any port).
/// [(port, [(node, proto)])]
pub fn clashes(uses: &[Use]) -> Vec<(u16, Vec<(String, &'static str)>)> {
    let mut by: Vec<(u16, Vec<(String, &'static str)>)> = vec![];
    for u in uses {
        match by
            .iter_mut()
            .find(|(p, v)| *p == u.port && v[0].0 == u.node)
        {
            Some((_, v)) => v.push((u.node.clone(), u.proto)),
            None => by.push((u.port, vec![(u.node.clone(), u.proto)])),
        }
    }
    by.retain(|(_, v)| v.len() > 1);
    by
}

/// Every port a new VPN port must not be: the VPN ports of all servers, the ports of tunnels (both
/// ends), Xray inbounds, servers being installed, and the well-known ones.
fn taken(app: &App, uses: &[Use]) -> HashSet<u16> {
    let mut t: HashSet<u16> = [22, 53, 80, 443, 853, 2053, 2083, 2087, 2096, 8080, 8880]
        .into_iter()
        .collect();
    if let Some(p) = app
        .env
        .get("HTTPS_PORT")
        .and_then(|p| p.trim().parse().ok())
    {
        t.insert(p);
    }
    t.extend(uses.iter().map(|u| u.port));
    for tu in crate::tunnelapi::tunnels() {
        t.extend(tu.needs.iter().map(|n| n.1));
        for (a, b) in tu.carries.tcp.iter().chain(tu.carries.udp.iter()) {
            t.insert(*a);
            t.insert(*b);
        }
    }
    for ib in crate::xray::panel::settings(app).inbounds {
        t.insert(ib.port);
    }
    for s in tp::servers(app).iter().filter(|s| !s.join.is_empty()) {
        t.extend(s.ports.iter().copied().filter(|p| *p > 0));
    }
    t
}

/// The first free port of a protocol's range
fn pick(taken: &mut HashSet<u16>, proto: &str) -> u16 {
    let ranges: &[(u16, u16)] = match proto {
        "wg" | "awg" => &[(51820, 51999), (52000, 52999)],
        _ => &[(8443, 8499), (30000, 30999)],
    };
    for (a, b) in ranges {
        if let Some(p) = (*a..=*b).find(|p| !taken.contains(p)) {
            taken.insert(p);
            return p;
        }
    }
    0
}

/// Free ports for a new server, one per `PROTOS`: [WireGuard, AmneziaWG, Hysteria2]
pub fn allocate(app: &App) -> Vec<u16> {
    let uses = all_uses(app);
    let mut t = taken(app, &uses);
    PROTOS.iter().map(|p| pick(&mut t, p)).collect()
}

/// The cores that should run on node `n` and are not installed there (`info` is its last report), each with the port it
/// gets: the one planned for the server, else a free one, kept so the next round asks for the same. A server from
/// before 4.0 does not say what it has: it has them all.
pub fn missing_cores(app: &App, n: &Node, info: &Value) -> HashMap<String, u16> {
    let Some(here) = info["installed"].as_array() else {
        return HashMap::new();
    };
    let off = crate::cores::off_list(app, &n.id);
    let need: Vec<usize> = PROTOS
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            !off.iter().any(|o| o == *c) && !here.iter().any(|h| h.as_str() == Some(**c))
        })
        .map(|(i, _)| i)
        .collect();
    if need.is_empty() {
        return HashMap::new();
    }
    let key = format!("core_ports_{}", n.id);
    let mut ports: Vec<u16> = serde_json::from_str(&app.db.get(&key)).unwrap_or_default();
    if ports.is_empty() {
        ports = tp::servers(app)
            .into_iter()
            .find(|s| s.node == n.id)
            .map(|s| s.ports)
            .unwrap_or_default();
    }
    ports.resize(PROTOS.len(), 0);
    if need.iter().any(|i| ports[*i] == 0) {
        let free = allocate(app);
        for i in &need {
            if ports[*i] == 0 {
                ports[*i] = free[*i];
            }
        }
    }
    let text = json!(ports).to_string();
    if app.db.get(&key) != text {
        app.db.set(&key, &text);
    }
    need.into_iter()
        .map(|i| (PROTOS[i].to_string(), ports[i]))
        .collect()
}

/// 3.85: whether a server's answer to a port change moved `proto`: its own entry of `status` (`{"ok": true}` or
/// `{"ok": false, "error": ...}`). An answer without one (refused as a whole, or an agent from before) moved it
/// only when the whole answer is ok.
fn port_moved(v: &Value, proto: &str) -> Result<(), String> {
    let st = &v["status"][proto];
    if st.is_object() {
        return if st["ok"].as_bool() == Some(true) {
            Ok(())
        } else {
            Err(st["error"].as_str().unwrap_or("not changed").to_string())
        };
    }
    // an agent from before 3.85: no status; its errors name the protocol first ("hy2: UDP port 1 is already in use")
    let own = v["errors"].as_array().and_then(|a| {
        a.iter()
            .filter_map(|x| x.as_str())
            .find(|e| e.split(':').next() == Some(proto))
            .map(|e| e.to_string())
    });
    if let Some(e) = own {
        return Err(e);
    }
    if v["ok"].as_bool() == Some(true) && v["error"].is_null() {
        return Ok(());
    }
    let why = v["error"].as_str().map(|e| e.to_string()).or_else(|| {
        v["errors"].as_array().map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        })
    });
    Err(why
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| "the server refused the change".into()))
}

/// 3.85: the moves that end the clashes: on one server, the first core keeps a port and every other core of that
/// server on it moves (`first == u.node` skipped exactly these: the clash is always within one server). `only`:
/// only that server's cores move. [(node, proto, old, new)]
fn plan_moves(
    uses: &[Use],
    t: &mut HashSet<u16>,
    only: Option<&str>,
) -> Vec<(String, &'static str, u16, u16)> {
    let mut held: HashSet<(String, u16)> = HashSet::new();
    let mut moves = vec![];
    for u in uses {
        if held.insert((u.node.clone(), u.port)) || only.is_some_and(|o| o != u.node) {
            continue;
        }
        let new = pick(t, u.proto);
        if new > 0 {
            moves.push((u.node.clone(), u.proto, u.port, new));
        }
    }
    moves
}

/// The agent server id of node `nid` ("local" for the panel server)
fn agent_of(app: &App, nid: &str) -> Option<String> {
    if nid == "local" {
        return Some("local".into());
    }
    tp::servers(app)
        .into_iter()
        .find(|s| s.node == nid)
        .map(|s| s.id)
}

/// Moves the VPN ports that clash with another server. `only`: move only that node's ports (a server
/// that just joined); None: every clash, the server that had the port first keeps it.
pub async fn fix_ports_of(app: &Arc<App>, only: Option<&str>) -> Value {
    let uses = all_uses(app);
    let mut t = taken(app, &uses);
    let mut report = vec![];
    // a port a tunnel of the controller brings to the server stays: the tunnel would lose it
    let moves: Vec<_> = plan_moves(&uses, &mut t, only)
        .into_iter()
        .filter(|(nid, p, old, new)| {
            let held = agent_of(app, nid).and_then(|a| crate::tunnelapi::carried_to(&a, *old, false));
            if let Some(tn) = &held {
                report.push(json!({ "server": nid, "proto": p, "old": old, "new": new, "ok": false,
                    "error": format!("the tunnel {} carries this port: change the tunnel first", tn) }));
            }
            held.is_none()
        })
        .collect();
    let mut by_node: HashMap<String, Vec<(&'static str, u16, u16)>> = HashMap::new();
    for (n, p, o, nw) in &moves {
        by_node.entry(n.clone()).or_default().push((p, *o, *nw));
    }
    for (nid, list) in by_node {
        let Some(n) = app.db.node(&nid) else { continue };
        let mut body = json!({});
        for (p, _, nw) in list.iter() {
            body[*p] = json!(nw);
        }
        let answer = if body.as_object().map(|o| !o.is_empty()).unwrap_or(false) {
            if nid == "local" {
                let b = body.clone();
                tokio::task::spawn_blocking(move || crate::admin::set_ports(&b))
                    .await
                    .ok()
            } else {
                crate::sync::remote_post_json(app, &n, "/agent/ports", &body).await
            }
        } else {
            None
        };
        for (p, old, new) in list {
            let moved = match &answer {
                Some(v) => port_moved(v, p),
                None => {
                    Err("the server did not answer (update its agent, then try again)".to_string())
                }
            };
            let failed = moved.is_err();
            report.push(json!({ "server": n.name, "proto": p, "old": old, "new": new, "ok": !failed, "error": moved.err().unwrap_or_default() }));
        }
    }
    if !report.is_empty() {
        crate::api::spawn_sync(app);
    }
    json!({ "ok": true, "moved": report })
}

async fn fix_ports(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    Json(fix_ports_of(&app, None).await).into_response()
}

/// The direct names of the servers (fr.example.com …), the IP each must point at and whether it does
async fn direct_get(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    Json(crate::direct::table(&app)).into_response()
}

/// { base: "example.com" } ("" = the panel domain without its first label)
async fn direct_put(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "nodes");
    let v = b["base"]
        .as_str()
        .unwrap_or("")
        .trim()
        .trim_matches('.')
        .to_ascii_lowercase();
    let ok = v.is_empty()
        || (v.contains('.')
            && v.len() <= 200
            && v.split('.').all(|l| {
                !l.is_empty()
                    && l.len() <= 63
                    && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            }));
    if !ok {
        return err(StatusCode::BAD_REQUEST, "not a domain (like example.com)");
    }
    app.db.set(crate::direct::BASE_KEY, &v);
    Json(crate::direct::table(&app)).into_response()
}

// ------------------------------------------------------------------ links between the two parts

/// The server whose one-time join token this is (its VPN part is joining)
pub fn join_server(app: &App, token: &str) -> Option<TServer> {
    if token.len() < 20 {
        return None;
    }
    tp::servers(app)
        .into_iter()
        .find(|s| !s.join.is_empty() && s.join_exp > now() && crate::util::ct_eq(&s.join, token))
}

/// Takes the join token of the server it belongs to out of the list (one registration at a time may use it):
/// the server, with the token as it was. `give_join_back` puts it back when that registration fails.
pub fn claim_join(app: &App, token: &str) -> Option<TServer> {
    if token.len() < 20 {
        return None;
    }
    let _edit = tp::servers_edit();
    let mut list = tp::servers(app);
    let s = list
        .iter_mut()
        .find(|s| !s.join.is_empty() && s.join_exp > now() && crate::util::ct_eq(&s.join, token))?;
    let taken = s.clone();
    s.join.clear();
    tp::save_servers(app, &list);
    Some(taken)
}

/// A claimed join token whose registration failed goes back to its server, unless the server got a new token
/// or a node meanwhile
pub fn give_join_back(app: &App, taken: &TServer) {
    let _edit = tp::servers_edit();
    let mut list = tp::servers(app);
    let Some(s) = list.iter_mut().find(|s| s.id == taken.id) else {
        return;
    };
    if s.join.is_empty() && s.join_exp == taken.join_exp && s.node == taken.node {
        s.join = taken.join.clone();
        tp::save_servers(app, &list);
    }
}

/// The server whose VPN part is node `nid`, when one is
pub fn node_owner(app: &App, nid: &str) -> Option<String> {
    tp::servers(app)
        .into_iter()
        .find(|s| s.node == nid)
        .map(|s| s.id)
}

/// The VPN part of server `sid` joined as node `nid`: linked, the token used up.
pub fn joined(app: &App, sid: &str, nid: &str) {
    let _edit = tp::servers_edit();
    let mut list = tp::servers(app);
    let Some(s) = list.iter_mut().find(|s| s.id == sid) else {
        return;
    };
    // a replaced machine came back as the same node: its cores, ports and users stay as they were
    if s.replace && s.node == nid {
        s.join.clear();
        s.replace = false;
        s.setup_at = 0;
        tp::save_servers(app, &list);
        eprintln!(
            "server {}: the new machine joined as the same node {}",
            sid, nid
        );
        return;
    }
    s.node = nid.to_string();
    s.join.clear();
    s.setup_at = 0;
    // off until switched on (Servers > the server's cores); the cores chosen when it was added are switched on now
    crate::cores::all_off(app, nid);
    let chosen = s.cores.clone();
    for c in chosen
        .iter()
        .filter(|c| matches!(c.as_str(), "wg" | "awg" | "hy2"))
    {
        if let Err(e) = crate::cores::set(app, nid, c, false) {
            eprintln!("server {}: {} not switched on: {}", sid, c, e);
        }
    }
    tp::save_servers(app, &list);
}

/// The cores picked in the installer's menu for the panel server itself (`CORES=` in kanki.env), put in
/// place once: the ones not picked are switched off on the panel server ("local"). Later switches in the
/// panel stay as the admin sets them; an install from before (no `CORES=` line) changes nothing.
pub fn install_cores(app: &App) {
    let Some(list) = app.env.get("CORES") else {
        return;
    };
    if app.db.get("install_cores_done") == "1" {
        return;
    }
    let chosen = clean_cores(&json!(list.split(',').collect::<Vec<_>>()));
    let has = |c: &str| chosen.iter().any(|x| x == c);
    for c in ["wg", "awg", "hy2"] {
        let _ = crate::cores::set(app, "local", c, !has(c));
    }
    app.db.set("install_cores_done", "1");
    eprintln!(
        "cores of this server from the installer: {}",
        if chosen.is_empty() {
            "none".to_string()
        } else {
            chosen.join(",")
        }
    );
}

/// The VPN cores a server can run
pub const ALL_CORES: [&str; 3] = ["wg", "awg", "hy2"];

/// The known cores of a list, in their order, once each
pub fn clean_cores(v: &Value) -> Vec<String> {
    let got: Vec<String> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str())
        .map(|x| x.trim().to_ascii_lowercase())
        .collect();
    ALL_CORES
        .iter()
        .filter(|c| got.iter().any(|g| g == *c))
        .map(|c| c.to_string())
        .collect()
}

/// A node was deleted: no server points to it any more
pub fn node_gone(app: &App, nid: &str) {
    let _edit = tp::servers_edit();
    let mut list = tp::servers(app);
    let mut any = false;
    for s in list.iter_mut().filter(|s| s.node == nid) {
        s.node.clear();
        s.ports.clear();
        s.vpn = false;
        any = true;
    }
    if any {
        tp::save_servers(app, &list);
    }
}

/// The address host of a node (its agent URL)
fn node_host(n: &Node) -> String {
    let rest = n.address.trim().split("://").last().unwrap_or("");
    let hp = rest.split('/').next().unwrap_or("");
    if let Some(v6) = hp.strip_prefix('[') {
        return v6.split(']').next().unwrap_or("").to_lowercase();
    }
    hp.split(':').next().unwrap_or("").to_lowercase()
}

/// Servers installed before 3.9 (a node and an agent on the same machine, added apart) are found and
/// linked: same address, or the agent reports from an IP the node's name resolves to.
pub async fn auto_link(app: &App) {
    let mut list = tp::servers(app);
    let nodes: Vec<Node> = app
        .db
        .nodes()
        .into_iter()
        .filter(|n| n.id != "local")
        .collect();
    let ids: HashSet<String> = nodes.iter().map(|n| n.id.clone()).collect();
    let mut changed = false;
    for s in list
        .iter_mut()
        .filter(|s| !s.node.is_empty() && !ids.contains(&s.node))
    {
        s.node.clear();
        changed = true;
    }
    let linked: HashSet<String> = list
        .iter()
        .map(|s| s.node.clone())
        .filter(|x| !x.is_empty())
        .collect();
    for n in nodes.iter().filter(|n| !linked.contains(&n.id)) {
        let host = node_host(n);
        if host.is_empty() {
            continue;
        }
        // a resolver that does not answer must not hold the loop (each name gets 5 s)
        let ips: Vec<String> = match tokio::time::timeout(
            std::time::Duration::from_secs(5),
            tokio::net::lookup_host((host.as_str(), 443u16)),
        )
        .await
        {
            Ok(Ok(it)) => it.map(|a| a.ip().to_string()).collect(),
            Ok(Err(e)) => {
                eprintln!("servers: {} does not resolve: {}", host, e);
                vec![]
            }
            Err(_) => {
                eprintln!("servers: {} did not resolve in time", host);
                vec![]
            }
        };
        let hit = list.iter_mut().find(|s| {
            if !s.node.is_empty() || !s.join.is_empty() {
                return false;
            }
            let ip = tp::agent_state(&s.id).map(|x| x.2).unwrap_or_default();
            s.addr.trim().to_lowercase() == host
                || (!ip.is_empty() && (ips.contains(&ip) || ip == host))
        });
        if let Some(s) = hit {
            s.node = n.id.clone();
            changed = true;
        }
    }
    if changed {
        // the name lookups above take time: a server added or changed meanwhile must not be lost, so only
        // the links found here go into the list as it is now
        let links: HashMap<String, String> = list.into_iter().map(|s| (s.id, s.node)).collect();
        let _edit = tp::servers_edit();
        let mut now_list = tp::servers(app);
        for s in now_list.iter_mut() {
            if let Some(node) = links.get(&s.id) {
                let gone = !s.node.is_empty() && !ids.contains(&s.node);
                if s.node.is_empty() || gone {
                    s.node = node.clone();
                }
            }
        }
        tp::save_servers(app, &now_list);
    }
}

pub async fn link_loop(app: Arc<App>) {
    tokio::time::sleep(std::time::Duration::from_secs(20)).await;
    loop {
        // while the panel moves to another server its lists are frozen: nothing is linked meanwhile
        if !crate::migrate::frozen() {
            auto_link(&app).await;
        }
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}

/// What the agent of server `s` is told about installing its VPN part: the request (until the agent
/// says it took it), or Null.
pub fn setup_for(app: &App, s: &TServer, reported: &Value) -> Value {
    if s.setup_at == 0 || s.join.is_empty() || s.join_exp <= now() || !s.node.is_empty() {
        return Value::Null;
    }
    if reported["req"].as_i64() == Some(s.setup_at) {
        return Value::Null;
    }
    json!({
        "req": s.setup_at,
        "panel": panel_url(app),
        "join": s.join,
        "ports": s.ports.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(","),
        "domain": s.domain,
        "repo": repo(),
        // only these are installed; one switched on later is installed then
        "cores": s.cores.join(","),
    })
}

// ------------------------------------------------------------------ the list

pub(crate) fn ver_lt(a: &str, b: &str) -> bool {
    crate::admin::newer(b, a)
}

/// The ports a server's agent reported listening on (with the program and its unit), or Null when it has not said
fn listen_json(sid: &str) -> Value {
    match tp::listening_on(sid) {
        Some(l) => json!(l
            .into_iter()
            .map(|(port, udp, prog, unit)| json!({ "port": port, "proto": if udp { "UDP" } else { "TCP" }, "prog": prog, "unit": unit }))
            .collect::<Vec<_>>()),
        None => Value::Null,
    }
}

fn ports_json(uses: &[Use], nid: &str) -> Value {
    let mut m = json!({});
    for u in uses.iter().filter(|u| u.node == nid) {
        m[u.proto] = json!(u.port);
    }
    m
}

async fn list(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    Json(list_json(&app)).into_response()
}

pub fn list_json(app: &App) -> Value {
    let users = app.db.users();
    let nodes = app.db.nodes();
    let uses = all_uses(app);
    let cl = clashes(&uses);
    let srv = tp::servers(app);
    let locs = tp::server_locs(app);
    let ccs = crate::exitgeo::all_cc(app);
    let tl = crate::tunnelapi::tunnels();
    let xr = crate::xray::panel::settings(app);
    let subs = crate::subiran::settings(app).server;
    let t = now();
    let names: HashMap<String, String> = nodes
        .iter()
        .map(|n| (n.id.clone(), n.name.clone()))
        .collect();
    let jobs = |sid: &str| {
        json!({
            "tunnels": tl.iter().filter(|x| x.entry == sid || x.exit == sid).count(),
            "tunnels_up": tl.iter().filter(|x| (x.entry == sid || x.exit == sid) && x.enabled).count(),
            "xray": xr.inbounds.iter().filter(|i| i.server == sid).count(),
            "xray_on": xr.on && xr.servers.iter().any(|x| x.server == sid),
            "subsrv": subs == sid,
        })
    };
    let node_v = |nid: &str| {
        nodes
            .iter()
            .find(|n| n.id == nid)
            .map(|n| crate::api::node_json(app, n, &users))
            .unwrap_or(Value::Null)
    };
    let mut out = vec![];
    // the panel server
    out.push(json!({
        "key": "local", "name": nodes.iter().find(|n| n.id == "local").map(|n| n.name.clone()).unwrap_or_else(|| "Main".into()),
        "local": true, "loc": locs.get("local").map(|x| x.0.clone()).unwrap_or_default(), "cc": crate::exitgeo::cc(app, "local"),
        "agent": { "id": "local", "online": true, "last_seen": t, "version": crate::VERSION, "addr": app.db.get("tun_local_addr") },
        "main": tp::main_of(app, "local"), "cdn": tp::cdn_of(app, "local"),
        "node": node_v("local"), "ports": ports_json(&uses, "local"), "jobs": jobs("local"), "command": Value::Null, "switches": cores_state(app, "local"),
        "tunnel": crate::twin::info(app, "local", Some("local")),
    }));
    let mut linked: HashSet<String> = HashSet::new();
    for s in &srv {
        let st = tp::agent_state(&s.id);
        let (at, ver, ip, setup) = st.clone().unwrap_or_default();
        let mut node = if s.node.is_empty() {
            Value::Null
        } else {
            node_v(&s.node)
        };
        // 3.71: one name for one machine everywhere (Servers, Tunnels, Firewall, Ports): the server's own name
        if let Some(o) = node.as_object_mut() {
            o.insert("name".into(), json!(s.name));
        }
        if !node.is_null() {
            linked.insert(s.node.clone());
        }
        let cc = Some(crate::exitgeo::cc(app, &s.node))
            .filter(|c| !c.is_empty() && !s.node.is_empty())
            .unwrap_or_else(|| {
                ccs.get(&crate::exitgeo::srv_key(&s.id))
                    .cloned()
                    .unwrap_or_default()
            });
        let pending = !s.join.is_empty() && s.join_exp > t;
        out.push(json!({
            "key": s.id, "name": s.name, "local": false, "main": tp::main_of(app, &s.id), "cdn": s.cdn,
            "loc": locs.get(&s.id).map(|x| x.0.clone()).unwrap_or_default(), "cc": cc,
            "agent": { "id": s.id, "online": at > 0 && t - at < 20, "last_seen": at, "version": ver.clone(), "ip": ip, "addr": s.addr,
                       "can_setup": !ver.is_empty() && !ver_lt(&ver, SETUP_FROM),
                       // the machine itself (Iran servers too, with no VPN part) and one-tap update from the panel
                       "stats": tp::agent_stats(&s.id),
                       // 3.71: what listens on it now (Ports page; an Iran server without a VPN part too)
                       "listen": listen_json(&s.id),
                       // only an older agent is offered the panel's version (a newer one is never moved back)
                       "can_update": at > 0 && t - at < 20 && !ver.is_empty() && ver_lt(&ver, crate::VERSION) },
            "node": node, "ports": if s.node.is_empty() { json!({}) } else { ports_json(&uses, &s.node) },
            // the ports a joined server really uses, not the ones planned when it joined (3.58.1)
            "planned": if !s.node.is_empty() && app.db.node(&s.node).is_some() { node_ports(app, &s.node) } else { s.ports.clone() }, "pending": pending, "vpn_wanted": s.vpn, "domain": s.domain, "ssl": !s.no_ssl,
            "setup": setup, "setup_asked": s.setup_at,
            "jobs": jobs(&s.id), "created": s.created, "switches": cores_state(app, &s.id),
            "tunnel": crate::twin::info(app, &s.id, Some(s.node.as_str()).filter(|n| !n.is_empty())),
        }));
    }
    // VPN nodes with no agent yet (added before 3.9)
    for n in nodes
        .iter()
        .filter(|n| n.id != "local" && !linked.contains(&n.id))
    {
        out.push(json!({
            "key": format!("node:{}", n.id), "name": n.name, "local": false,
            "loc": if crate::exitgeo::cc(app, &n.id) == "IR" { "iran" } else { "abroad" }, "cc": crate::exitgeo::cc(app, &n.id),
            "agent": Value::Null, "node": node_v(&n.id), "ports": ports_json(&uses, &n.id), "jobs": Value::Null, "switches": cores_state(app, &format!("node:{}", n.id)),
            "tunnel": crate::twin::info(app, &format!("node:{}", n.id), Some(n.id.as_str())),
        }));
    }
    let clash: Vec<Value> = cl
        .iter()
        .map(|(p, v)| json!({ "port": p, "users": v.iter().map(|(n, pr)| json!({ "node": n, "name": names.get(n).cloned().unwrap_or(n.clone()), "proto": pr })).collect::<Vec<_>>() }))
        .collect();
    json!({ "servers": out, "clashes": clash, "panel": panel_url(app), "repo": repo(), "version": crate::VERSION, "core_off": crate::cores::load_effective(app) })
}

// ------------------------------------------------------------------ add / complete / switch / remove

fn clean_loc(v: &str) -> String {
    if v == "iran" || v == "abroad" {
        v.into()
    } else {
        String::new()
    }
}

fn clean_domain(d: &str) -> String {
    let d = d.trim().trim_matches('.').to_ascii_lowercase();
    let ok = d.len() >= 4
        && d.contains('.')
        && d.parse::<std::net::IpAddr>().is_err()
        && d.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        });
    if ok {
        d
    } else {
        String::new()
    }
}

/// A new server. Abroad the VPN part is installed when it serves users or a VPN core is ticked (`with_vpn`), with only
/// the ticked cores; otherwise only the server agent, and switching a VPN core on later installs it by itself
/// (`ask_vpn_install`). In Iran only the server agent (4.0): those servers carry tunnels, they run no core.
fn new_server(
    app: &App,
    name: String,
    loc: String,
    domain: String,
    vpn: Option<bool>,
    with_vpn: bool,
) -> TServer {
    let abroad = loc != "iran";
    let with_vpn = abroad && (with_vpn || vpn == Some(true));
    let vpn = vpn.filter(|_| abroad);
    TServer {
        id: format!("t{}", rand_token(7).to_lowercase()),
        name,
        token: rand_token(40),
        created: now(),
        join: if with_vpn {
            rand_token(40)
        } else {
            String::new()
        },
        join_exp: if with_vpn { now() + JOIN_VALID } else { 0 },
        vpn: vpn.unwrap_or(with_vpn),
        ports: if with_vpn { allocate(app) } else { vec![] },
        loc,
        domain,
        ..Default::default()
    }
}

/// A server made without the VPN part: its command installs only the server agent
fn agent_only(s: &TServer) -> bool {
    s.node.is_empty() && s.join.is_empty()
}

/// { name, loc: iran|abroad, domain?, vpn? } -> a new server and the one command for it
async fn add(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "nodes");
    // 3.85: the answer holds the new server's agent token and join token: a login, not an API token
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    panel_pin(&app).await;
    let edit = tp::servers_edit();
    let mut list = tp::servers(&app);
    let name = b["name"]
        .as_str()
        .unwrap_or("")
        .trim()
        .chars()
        .take(40)
        .collect::<String>();
    let loc = clean_loc(b["loc"].as_str().unwrap_or(""));
    let domain = clean_domain(b["domain"].as_str().unwrap_or(""));
    if !b["domain"].as_str().unwrap_or("").trim().is_empty() && domain.is_empty() {
        return err(
            StatusCode::BAD_REQUEST,
            "the domain is not valid (like node1.example.com, not an IP)",
        );
    }
    let name = if name.is_empty() {
        format!("server-{}", list.len() + 1)
    } else {
        name
    };
    let cores = clean_cores(&b["cores"]);
    let mut s = new_server(
        &app,
        name,
        loc,
        domain,
        b["vpn"].as_bool(),
        !cores.is_empty(),
    );
    // only the tunnel agent, no VPN part
    if b["agent_only"].as_bool() == Some(true) {
        s.join.clear();
        s.join_exp = 0;
        s.ports.clear();
        s.vpn = false;
    }
    // the cores to switch on when it joins
    if !s.join.is_empty() {
        s.cores = cores;
    }
    // «SSL»: on by default abroad, off in Iran (port 80 is often closed there)
    s.no_ssl = !b["ssl"].as_bool().unwrap_or(s.loc != "iran");
    // 4.0: only SSH and what the panel opens there stays reachable (unticked in the form: the firewall is left alone)
    s.fw_guard = b["firewall"].as_bool().unwrap_or(true);
    list.push(s.clone());
    tp::save_servers(&app, &list);
    drop(edit);
    // Xray runs in the agent, which the server has from its first start: ticked, it is set up for it now (the
    // agent picks it up when it connects)
    let ticked = |c: &str| {
        b["cores"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(c)))
    };
    if ticked("xray") {
        crate::xray::panel::ensure_server(&app, &s.id);
    }
    Json(json!({ "ok": true, "id": s.id, "command": command(&app, &s), "expires": s.join_exp, "ports": s.ports })).into_response()
}

/// { what: deps | os | reboot }: brings the programs beside Kanki's (Caddy, Hysteria2) or the system's packages of one
/// server up to date, or reboots it. A login session only: it can end users' connections.
async fn upkeep(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    let Some(what) = tp::upkeep::WHAT
        .iter()
        .find(|w| b["what"].as_str() == Some(**w))
    else {
        return err(StatusCode::BAD_REQUEST, "what: deps, os or reboot");
    };
    if id != "local" {
        let known = tp::servers(&app).iter().any(|s| s.id == id);
        if !known {
            return err(StatusCode::NOT_FOUND, "unknown server");
        }
        let heard = tp::agent_state(&id).map(|x| x.0).unwrap_or(0);
        if now() - heard > 60 {
            return err(
                StatusCode::CONFLICT,
                "this server is not connected to the panel right now",
            );
        }
    }
    tp::upkeep::order(&app, std::slice::from_ref(&id), what, tp::upkeep::now_ms());
    crate::events::acted(&app, &id, if *what == "os" { "os_update" } else { what });
    Json(json!({ "ok": true })).into_response()
}

/// One server takes the panel's program (an Iran server too: it never needs GitHub). Its VPN part, if
/// any, runs the same file and restarts with it.
async fn update_one(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "admin");
    if !tp::servers(&app).iter().any(|s| s.id == id) {
        return err(StatusCode::NOT_FOUND, "unknown server");
    }
    tp::ask_update_one(&app, &id);
    crate::events::acted(&app, &id, "update");
    Json(json!({ "ok": true, "version": crate::VERSION })).into_response()
}

/// { addr }: this server moves to a new machine (the old one died, or its IP was filtered). Gives the
/// same command with a fresh join token: run on the new machine, the agent comes back as this server
/// (its tunnels, Xray, Kanki DNS and the subscription relay come back by themselves)
/// and its VPN part re-registers as the same node (same cores, ports and users; SSL is taken again for
/// its domain). `addr` is the new IP or domain other servers dial ("" = the address it reports from).
async fn replace_machine(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    let addr = b["addr"].as_str().unwrap_or("").trim().to_string();
    if !addr.is_empty() && !crate::twin::valid_host(&addr) {
        return err(
            StatusCode::BAD_REQUEST,
            "the new address must be an IP or a domain",
        );
    }
    panel_pin(&app).await;
    let edit = tp::servers_edit();
    let mut list = tp::servers(&app);
    let Some(s) = list.iter_mut().find(|s| s.id == id) else {
        return err(StatusCode::NOT_FOUND, "unknown server");
    };
    if b.get("addr").is_some() {
        s.addr = addr;
    }
    // a server with a VPN part re-joins as that node; one without (an agent only) needs no join
    let node_alive = !s.node.is_empty() && app.db.node(&s.node).is_some();
    if node_alive {
        s.join = rand_token(40);
        s.join_exp = now() + JOIN_VALID;
        s.replace = true;
    } else {
        s.replace = false;
    }
    // 3.58.1: the ports the node really uses now (the ones planned at join time could have moved since), each
    // protocol on its own: one the node reports replaces the planned one, one it does not report keeps it
    if node_alive {
        s.ports = merge_ports(&s.ports, &node_ports(&app, &s.node));
        // only the cores it runs are installed on the new machine
        let off = crate::cores::off_list(&app, &s.node);
        s.cores = ALL_CORES
            .iter()
            .filter(|c| !off.iter().any(|o| o == *c))
            .map(|c| c.to_string())
            .collect();
    }
    let mut c = s.clone();
    tp::save_servers(&app, &list);
    drop(edit);
    if !node_alive {
        c.join.clear();
    }
    crate::events::acted(&app, &c.id, "replace");
    Json(json!({ "ok": true, "command": command(&app, &c), "expires": c.join_exp, "node": node_alive })).into_response()
}

/// [WireGuard, AmneziaWG, Hysteria2] ports node `nid` uses now (0 = none known)
fn node_ports(app: &App, nid: &str) -> Vec<u16> {
    let info = app
        .db
        .node(nid)
        .map(|n| crate::api::node_info(&n))
        .unwrap_or(Value::Null);
    // a number out of the port range is no port (it was cut to 16 bits: 65537 read as 1)
    let p = |k: &str| {
        info[k]
            .as_str()
            .and_then(|x| x.trim().parse().ok())
            .or_else(|| info[k].as_u64().and_then(|x| u16::try_from(x).ok()))
            .unwrap_or(0)
    };
    vec![p("wg_port"), p("awg_port"), p("hy2_port")]
}

/// The planned ports with each one the node reports now (non-zero) in its place
fn merge_ports(planned: &[u16], now: &[u16]) -> Vec<u16> {
    (0..PROTOS.len())
        .map(|i| {
            now.get(i)
                .copied()
                .filter(|p| *p > 0)
                .or_else(|| planned.get(i).copied())
                .unwrap_or(0)
        })
        .collect()
}

/// The command of a server again (a new join token when the old one ran out)
async fn command_again(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    // 3.85: the command carries the server's agent token (its whole identity): a login, not an API token
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    panel_pin(&app).await;
    let edit = tp::servers_edit();
    let mut list = tp::servers(&app);
    let Some(s) = list.iter_mut().find(|s| s.id == id) else {
        return err(StatusCode::NOT_FOUND, "unknown server");
    };
    let relay = agent_only(s);
    if !relay && s.node.is_empty() && (s.join.is_empty() || s.join_exp <= now()) {
        s.join = rand_token(40);
        s.join_exp = now() + JOIN_VALID;
        if s.ports.len() != PROTOS.len() {
            s.ports = vec![];
        }
    }
    let need_ports = !relay && s.node.is_empty() && s.ports.is_empty();
    let s2 = s.clone();
    tp::save_servers(&app, &list);
    let s = if need_ports {
        let ports = allocate(&app);
        let mut list = tp::servers(&app);
        if let Some(x) = list.iter_mut().find(|x| x.id == id) {
            x.ports = ports;
        }
        tp::save_servers(&app, &list);
        list.into_iter().find(|x| x.id == id).unwrap_or(s2)
    } else {
        s2
    };
    drop(edit);
    // a server whose VPN part already joined only needs the agent part again
    let mut c = s.clone();
    if !s.node.is_empty() {
        c.join.clear();
    }
    Json(json!({ "ok": true, "command": command(&app, &c), "expires": s.join_exp })).into_response()
}

const BAD_ADDR: &str =
    "server address: a domain or IP only, without port, space or / (like ir.example.com)";

/// { name?, loc?, addr?, tunnel?, tunnel_core? }
async fn edit(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    // everything is checked first: a refused field leaves every other one as it was
    let known = match id.strip_prefix("node:") {
        Some(nid) => app.db.node(nid).is_some(),
        None => id == "local" || tp::servers(&app).iter().any(|s| s.id == id),
    };
    if !known {
        return err(StatusCode::NOT_FOUND, "unknown server");
    }
    // { tunnel: { name } }: the name of this server's tunnel configs in the app
    let twin = match b
        .get("tunnel")
        .filter(|t| t.is_object())
        .map(crate::twin::check)
    {
        Some(Ok(o)) => Some(o),
        Some(Err(e)) => return err(StatusCode::BAD_REQUEST, &e),
        None => None,
    };
    // { tunnel_core: { core, host } }: from an older page; only checked (a core has no address of its own since 3.61)
    if let Some(Err(e)) = b
        .get("tunnel_core")
        .filter(|t| t.is_object())
        .map(crate::twin::check_core)
    {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    let addr = b["addr"].as_str().map(|a| a.trim().to_string());
    if addr
        .as_deref()
        .is_some_and(|a| !a.is_empty() && !crate::twin::valid_host(a))
    {
        return err(StatusCode::BAD_REQUEST, BAD_ADDR);
    }
    let name = b["name"]
        .as_str()
        .map(|s| s.trim().chars().take(40).collect::<String>())
        .filter(|s| !s.is_empty());
    // { cdn }: its domain behind a CDN
    let main = addr.clone().unwrap_or_else(|| tp::main_of(&app, &id));
    let cdn = match b["cdn"]
        .as_str()
        .map(|c| tp::clean_cdn(c, &[&main]))
        .transpose()
    {
        Ok(c) => c,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    // the addresses before the change: tunnels dialed at them follow at the end
    let was = (tp::main_of(&app, &id), tp::cdn_of(&app, &id));
    if cdn.as_deref() == Some("") {
        if let Some(t) = crate::tunnelapi::dialed_at(&id, &was.1).first() {
            return err(
                StatusCode::CONFLICT,
                &format!(
                    "tunnel {} goes through this CDN address: switch it to the main address first",
                    t.name
                ),
            );
        }
    }
    if let Some(o) = twin {
        crate::twin::put_opt(&app, &id, o);
    }
    let rename = |nid: &str, n: &str| match app
        .db
        .exec("UPDATE nodes SET name=?1 WHERE id=?2", &[&n, &nid])
    {
        Ok(_) => None,
        Err(e) => Some(err(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("the name was not saved: {}", e),
        )),
    };
    if id == "local" {
        if let Some(r) = name.as_deref().and_then(|n| rename("local", n)) {
            return r;
        }
        if let Some(l) = b["loc"].as_str() {
            app.db.set("tun_local_loc", &clean_loc(l));
        }
        if let Some(a) = &addr {
            app.db.set("tun_local_addr", a);
        }
        if let Some(c) = &cdn {
            tp::set_cdn(&app, "local", c);
        }
        return addresses_moved(&app, &id, was).await;
    }
    if let Some(nid) = id.strip_prefix("node:") {
        if let Some(r) = name.as_deref().and_then(|n| rename(nid, n)) {
            return r;
        }
        return Json(json!({ "ok": true })).into_response();
    }
    let guard = tp::servers_edit();
    let mut list = tp::servers(&app);
    let Some(s) = list.iter_mut().find(|s| s.id == id) else {
        return err(StatusCode::NOT_FOUND, "unknown server");
    };
    if let Some(n) = name {
        s.name = n;
        if !s.node.is_empty() {
            if let Some(r) = rename(&s.node, &s.name) {
                return r;
            }
        }
    }
    if let Some(l) = b["loc"].as_str() {
        s.loc = clean_loc(l);
    }
    if let Some(v) = b["ssl"].as_bool() {
        s.no_ssl = !v;
    }
    if let Some(c) = cdn {
        s.cdn = c;
    }
    // the main address is one for everything: what other servers dial, what users connect to, what Xray's links say
    let moved = addr.filter(|a| *a != s.addr);
    let node = s.node.clone();
    if let Some(a) = &moved {
        s.addr = a.clone();
    }
    tp::save_servers(&app, &list);
    drop(guard);
    if let Some(a) = moved.filter(|a| !a.is_empty()) {
        if !node.is_empty() {
            if let Err(e) = app.db.exec(
                "UPDATE nodes SET endpoint=?1, endpoint_mode='custom' WHERE id=?2",
                &[&a, &node],
            ) {
                return err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("the address was not saved: {}", e),
                );
            }
        }
        crate::xray::panel::set_address(&app, &id, &a);
    }
    addresses_moved(&app, &id, was).await
}

/// The end of a server's change: the tunnels dialed at its old main or CDN address get the new one (`was` = both
/// before)
async fn addresses_moved(app: &App, id: &str, was: (String, String)) -> Response {
    let mut moved = 0;
    for (old, new) in [(was.0, tp::main_of(app, id)), (was.1, tp::cdn_of(app, id))] {
        match crate::tunnelapi::follow_address(app, id, &old, &new).await {
            Ok(n) => moved += n,
            Err(e) => {
                return err(
                    StatusCode::BAD_GATEWAY,
                    &format!(
                        "the address is saved, but a tunnel still uses the old one: {}",
                        e
                    ),
                )
            }
        }
    }
    Json(json!({ "ok": true, "tunnels": moved })).into_response()
}

/// Installs the part a server is missing, from the panel: a VPN node gets the agent next to it; an
/// agent server installs the VPN part itself. { vpn?: serve users once installed, domain? }
async fn complete(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    body: Option<Json<Value>>,
) -> Response {
    guard!(app, h, "nodes");
    let b = body.map(|j| j.0).unwrap_or(Value::Null);
    if let Some(nid) = id.strip_prefix("node:") {
        let Some(n) = app.db.node(nid) else {
            return err(StatusCode::NOT_FOUND, "unknown server");
        };
        // already has its agent (a second click): keep that one, so its key is not replaced
        if let Some(s) = tp::servers(&app).into_iter().find(|s| s.node == n.id) {
            return Json(json!({ "ok": true, "id": s.id })).into_response();
        }
        let cc = crate::exitgeo::cc(&app, &n.id);
        let s = TServer {
            id: format!("t{}", rand_token(7).to_lowercase()),
            name: n.name.clone(),
            token: rand_token(40),
            node: n.id.clone(),
            loc: if cc == "IR" {
                "iran".into()
            } else if cc.is_empty() {
                String::new()
            } else {
                "abroad".into()
            },
            created: now(),
            vpn: n.enabled,
            ..Default::default()
        };
        let r = crate::sync::remote_post_json(
            &app,
            &n,
            "/agent/setup-tunnel",
            &json!({ "panel": panel_url(&app), "id": s.id, "token": s.token }),
        )
        .await;
        return match r {
            Some(v) if v["ok"].as_bool() == Some(true) => {
                let _edit = tp::servers_edit();
                let mut list = tp::servers(&app);
                list.push(s.clone());
                tp::save_servers(&app, &list);
                Json(json!({ "ok": true, "id": s.id })).into_response()
            }
            Some(v) if v["error"].is_string() => {
                err(StatusCode::BAD_GATEWAY, v["error"].as_str().unwrap_or(""))
            }
            _ => err(
                StatusCode::BAD_GATEWAY,
                "this server's agent is older: press Update on it first, then try again",
            ),
        };
    }
    let serve = b["vpn"].as_bool().unwrap_or(true);
    let domain = b["domain"].as_str().map(clean_domain);
    match ask_vpn_install(&app, &id, serve, domain, &[]) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err((code, e)) => err(code, &e),
    }
}

/// Asks the agent of server `id` to install the VPN part (it runs the installer itself and joins as a
/// node); `cores` are switched on when it joins, on top of the ones already asked for. Never on a server in Iran.
/// A request still running only takes the new cores.
pub(crate) fn ask_vpn_install(
    app: &App,
    id: &str,
    serve: bool,
    domain: Option<String>,
    cores: &[&str],
) -> Result<(), (StatusCode, String)> {
    let _g = install_lock().lock().unwrap_or_else(|e| e.into_inner());
    let _edit = tp::servers_edit();
    let mut list = tp::servers(app);
    let Some(s) = list.iter_mut().find(|s| s.id == id) else {
        return Err((StatusCode::NOT_FOUND, "unknown server".into()));
    };
    if !s.node.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "this server already has everything installed".into(),
        ));
    }
    if s.loc == "iran" {
        return Err((
            StatusCode::CONFLICT,
            crate::access::IRAN_NO_CORES.to_string(),
        ));
    }
    let add = |s: &mut TServer| {
        for c in cores {
            if ALL_CORES.contains(c) && !s.cores.iter().any(|x| x == c) {
                s.cores.push(c.to_string());
            }
        }
        s.cores = clean_cores(&json!(s.cores));
    };
    if s.setup_at > 0 && !s.join.is_empty() && s.join_exp > now() {
        add(s);
        s.vpn = s.vpn || serve;
        tp::save_servers(app, &list);
        return Ok(());
    }
    let (at, ver, _, _) = tp::agent_state(&s.id).unwrap_or_default();
    if at == 0 || now() - at > 60 {
        return Err((
            StatusCode::CONFLICT,
            "this server is not connected to the panel right now".into(),
        ));
    }
    if ver.is_empty() || ver_lt(&ver, SETUP_FROM) {
        return Err((StatusCode::CONFLICT, "this server's agent is older: press Update all first (it takes a minute), then try again".into()));
    }
    if let Some(d) = domain {
        s.domain = d;
    }
    add(s);
    s.vpn = serve;
    s.join = rand_token(40);
    s.join_exp = now() + SETUP_JOIN_VALID;
    s.setup_at = now();
    let need = s.ports.len() != PROTOS.len();
    tp::save_servers(app, &list);
    if need {
        let ports = allocate(app);
        let mut list = tp::servers(app);
        if let Some(x) = list.iter_mut().find(|x| x.id == id) {
            x.ports = ports;
        }
        tp::save_servers(app, &list);
    }
    Ok(())
}

/// One change at a time to the VPN cores asked for an install (two switches flipped together both count)
fn install_lock() -> &'static std::sync::Mutex<()> {
    static L: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(|| std::sync::Mutex::new(()))
}

/// The VPN cores asked to be switched on when the VPN part being installed on agent server `sid` joins
fn install_wanted(app: &App, sid: &str) -> Option<Vec<String>> {
    tp::servers(app)
        .into_iter()
        .find(|s| {
            s.id == sid
                && s.node.is_empty()
                && s.setup_at > 0
                && !s.join.is_empty()
                && s.join_exp > now()
        })
        .map(|s| s.cores)
}

/// The VPN node of a server key ("local", "node:<id>" or an agent server linked to a node)
#[allow(clippy::result_large_err)] // the error is the ready axum answer (404/400)
fn node_of_key(app: &App, id: &str) -> Result<String, Response> {
    if id == "local" {
        return Ok("local".into());
    }
    if let Some(n) = id.strip_prefix("node:") {
        return Ok(n.to_string());
    }
    let list = tp::servers(app);
    let Some(s) = list.iter().find(|s| s.id == id) else {
        return Err(err(StatusCode::NOT_FOUND, "unknown server"));
    };
    if s.node.is_empty() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "the VPN is not installed on this server yet",
        ));
    }
    Ok(s.node.clone())
}

/// Who else uses UDP `port` for a VPN protocol (another server, or another protocol of this one)
fn port_user(app: &App, nid: &str, proto: &str, port: u16) -> Option<String> {
    let names: HashMap<String, String> =
        app.db.nodes().into_iter().map(|n| (n.id, n.name)).collect();
    all_uses(app)
        .into_iter()
        .find(|u| u.port == port && !(u.node == nid && u.proto == proto))
        .map(|u| {
            format!(
                "UDP {} is already used by {} ({})",
                port,
                names.get(&u.node).cloned().unwrap_or(u.node.clone()),
                crate::access::core_name(u.proto)
            )
        })
}

/// { wg?, awg?, hy2? }: new ports for this server's VPN. A port another server (or another
/// protocol here) uses is refused, so a tunnel entry can always carry every server.
async fn set_ports(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    let nid = match node_of_key(&app, &id) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let Some(n) = app.db.node(&nid) else {
        return err(StatusCode::NOT_FOUND, "unknown server");
    };
    let mut want: Vec<(&'static str, u16)> = vec![];
    for p in PROTOS {
        if b[p].is_null() {
            continue;
        }
        match num(&b[p]) {
            Some(port) => want.push((p, port)),
            None => return err(StatusCode::BAD_REQUEST, "a port must be 1-65535"),
        }
    }
    for (i, (p, port)) in want.iter().enumerate() {
        if want.iter().skip(i + 1).any(|(_, q)| q == port) {
            return err(
                StatusCode::BAD_REQUEST,
                "two protocols cannot share one port",
            );
        }
        if let Some(e) = port_user(&app, &nid, p, *port) {
            return err(StatusCode::CONFLICT, &e);
        }
    }
    // 3.85: the ports this server's cores have now (a moved one takes its tunnels along) and every other port the
    // panel knows taken (tunnels, Xray, servers being installed) or that a program holds on the server
    let uses = all_uses(&app);
    let old_ports: HashMap<&str, u16> = uses
        .iter()
        .filter(|u| u.node == nid)
        .map(|u| (u.proto, u.port))
        .collect();
    let others: Vec<Use> = uses.into_iter().filter(|u| u.node != nid).collect();
    let t = taken(&app, &others);
    for (p, port) in want.iter() {
        if old_ports.get(p) == Some(port) {
            continue;
        }
        if t.contains(port) || old_ports.values().any(|o| o == port) {
            return err(
                StatusCode::CONFLICT,
                &format!(
                    "UDP {} is already used by the panel (a tunnel, Xray, or a well-known port)",
                    port
                ),
            );
        }
        if let Some(e) = tp::port_busy(&app, &nid, *port, true, &[]) {
            return err(StatusCode::CONFLICT, &e);
        }
        // the old port is brought here by a tunnel of the controller: it would lose it
        let carried = old_ports.get(p).copied().filter(|o| *o > 0).and_then(|o| {
            agent_of(&app, &nid).and_then(|a| crate::tunnelapi::carried_to(&a, o, false))
        });
        if let Some(tn) = carried {
            return err(
                StatusCode::CONFLICT,
                &format!(
                    "the tunnel {} carries this port: change the tunnel first",
                    tn
                ),
            );
        }
    }
    let mut body = json!({});
    for (p, port) in want.iter() {
        body[*p] = json!(port);
    }
    let mut errors: Vec<String> = vec![];
    if body.as_object().map(|o| !o.is_empty()).unwrap_or(false) {
        let r = if nid == "local" {
            let b2 = body.clone();
            tokio::task::spawn_blocking(move || crate::admin::set_ports(&b2))
                .await
                .ok()
        } else {
            crate::sync::remote_post_json(&app, &n, "/agent/ports", &body).await
        };
        for (p, _) in want.iter() {
            let moved = match &r {
                Some(v) => port_moved(v, p),
                None => Err(
                    "the server did not answer: press Update agent on it, then try again".into(),
                ),
            };
            if let Err(e) = moved {
                errors.push(format!("{}: {}", crate::access::core_name(p), e));
            }
        }
    }
    crate::api::spawn_sync(&app);
    if errors.is_empty() {
        crate::events::acted(&app, &id, "ports");
        Json(json!({ "ok": true })).into_response()
    } else {
        err(StatusCode::BAD_GATEWAY, &errors.join("; "))
    }
}

/// The four cores of a server in the panel's order
pub const SWITCH_CORES: [&str; 4] = ["wg", "awg", "xray", "hy2"];

/// The VPN node and the agent server of a server key ("local", an agent id, or "node:<id>")
pub(crate) fn parts_of_key(app: &App, key: &str) -> (Option<String>, Option<String>) {
    if key == "local" {
        return (app.db.node("local").map(|n| n.id), Some("local".into()));
    }
    if let Some(n) = key.strip_prefix("node:") {
        return (app.db.node(n).map(|x| x.id), agent_of(app, n));
    }
    match tp::servers(app).into_iter().find(|s| s.id == key) {
        Some(s) => (
            Some(s.node).filter(|n| !n.is_empty() && app.db.node(n).is_some()),
            Some(s.id),
        ),
        None => (None, None),
    }
}

/// What each core of a server can do and does now: { core: { can, on, why } }. `can` false = the part
/// it runs in is missing (no VPN node: WireGuard, AmneziaWG, Hysteria2; no agent: Xray)
/// or the server's role does not run it (`why` says which).
pub fn cores_state(app: &App, key: &str) -> Value {
    let (node, agent) = parts_of_key(app, key);
    let role = node
        .as_deref()
        .map(|n| crate::access::node_role(app, n))
        .or_else(|| agent.as_deref().map(|a| crate::access::server_role(app, a)))
        .unwrap_or(crate::access::Role::Hybrid);
    let info = node
        .as_deref()
        .and_then(|n| app.db.node(n))
        .map(|n| crate::api::node_info(&n))
        .unwrap_or(Value::Null);
    let mut m = serde_json::Map::new();
    for c in SWITCH_CORES {
        let vpn = c != "xray";
        // Xray runs in the server agent: its role and location decide (an Iran server never runs Xray)
        let refused = match (&node, &agent) {
            (_, Some(a)) if crate::access::in_iran(app, a) => {
                crate::access::server_refusal(app, a, c)
            }
            (Some(n), _) if vpn => {
                (!crate::access::node_allows(app, n, c)).then(|| role.refusal(c))
            }
            (_, Some(a)) if !vpn => crate::access::server_refusal(app, a, c),
            _ => (!role.allows(c)).then(|| role.refusal(c)),
        };
        let (can, on, why) = if let Some(why) = refused {
            (false, false, why)
        } else if vpn {
            match &node {
                // an agent server without its VPN part: switching a VPN core on
                // installs it (`ask_vpn_install`); the cores asked for show on until it joins
                None if agent.is_some() => (
                    true,
                    agent
                        .as_deref()
                        .and_then(|a| install_wanted(app, a))
                        .is_some_and(|w| w.iter().any(|x| x == c)),
                    String::new(),
                ),
                None => (
                    false,
                    false,
                    "the VPN part is not installed on this server".to_string(),
                ),
                Some(n) => (true, !crate::cores::is_off(app, n, c), String::new()),
            }
        } else {
            match &agent {
                None => (
                    false,
                    false,
                    "the server agent is not installed on this server".to_string(),
                ),
                Some(a) => (true, crate::xray::panel::runs_on(app, a), String::new()),
            }
        };
        let mut st = json!({ "can": can, "on": on, "why": why });
        if vpn {
            // a server from before 4.0 does not say what it has: it has them all
            st["installed"] = json!(
                node.is_some()
                    && info["installed"]
                        .as_array()
                        .is_none_or(|l| l.iter().any(|x| x.as_str() == Some(c)))
            );
            if info["core_setup"][c].is_object() {
                st["setup"] = info["core_setup"][c].clone();
            }
        }
        m.insert(c.to_string(), st);
    }
    // the VPN part is not there yet: a VPN core switched on installs it; `installing` while it runs
    let installing = node.is_none()
        && agent
            .as_deref()
            .is_some_and(|a| install_wanted(app, a).is_some());
    json!({ "role": role.as_str(), "cores": m, "vpn_part": node.is_some(), "installing": installing })
}

/// { wg?, awg?, xray?, hy2?: bool } — switches the given cores of this server on or off at once. Everything is
/// checked before anything changes; a core switched off keeps its settings (Xray inbounds), switching it on
/// again brings them back. Xray switched on for the first time gets a server entry with what the server reports
/// (nothing to type).
async fn cores_set(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    let Some(obj) = b.as_object() else {
        return err(StatusCode::BAD_REQUEST, "send { core: true | false }");
    };
    let (node, agent) = parts_of_key(&app, &id);
    if node.is_none() && agent.is_none() {
        return err(StatusCode::NOT_FOUND, "unknown server");
    }
    let mut want: Vec<(&'static str, bool)> = vec![];
    for (k, v) in obj {
        let Some(c) = SWITCH_CORES.iter().find(|c| **c == k.as_str()) else {
            return err(
                StatusCode::BAD_REQUEST,
                &format!("unknown core: {}", k.chars().take(20).collect::<String>()),
            );
        };
        let Some(on) = v.as_bool() else {
            return err(StatusCode::BAD_REQUEST, "each core is true or false");
        };
        want.push((c, on));
    }
    let st = cores_state(&app, &id);
    for (c, on) in &want {
        let x = &st["cores"][*c];
        if *on && x["can"].as_bool() != Some(true) {
            let why = x["why"]
                .as_str()
                .unwrap_or("this core cannot run here")
                .to_string();
            return err(StatusCode::CONFLICT, &why);
        }
    }
    // no VPN part yet: the VPN cores switched on install it, and start when it
    // joins; the ones switched off are taken out of that list
    if node.is_none() {
        if let Some(a) = agent.as_deref() {
            let on: Vec<&str> = want
                .iter()
                .filter(|(c, on)| *on && ALL_CORES.contains(c))
                .map(|(c, _)| *c)
                .collect();
            let off: Vec<&str> = want
                .iter()
                .filter(|(c, on)| !*on && ALL_CORES.contains(c))
                .map(|(c, _)| *c)
                .collect();
            if !on.is_empty() {
                if let Err((code, e)) = ask_vpn_install(&app, a, true, None, &on) {
                    return err(code, &e);
                }
            }
            if !off.is_empty() {
                let _g = install_lock().lock().unwrap_or_else(|e| e.into_inner());
                let _edit = tp::servers_edit();
                let mut list = tp::servers(&app);
                if let Some(s) = list.iter_mut().find(|s| s.id == a) {
                    s.cores.retain(|c| !off.contains(&c.as_str()));
                    tp::save_servers(&app, &list);
                }
            }
        }
    }
    for (c, on) in want {
        let r = match c {
            "xray" => match agent.as_deref() {
                Some(a) => {
                    if on {
                        crate::xray::panel::ensure_server(&app, a);
                    }
                    // switching off a core that was never set up changes nothing
                    if !on && !crate::xray::panel::has_server(&app, a) {
                        Ok(())
                    } else {
                        crate::access::set_agent_off(&app, a, c, !on)
                    }
                }
                None => Ok(()),
            },
            _ => match node.as_deref() {
                Some(n) => crate::cores::set(&app, n, c, !on),
                None => Ok(()),
            },
        };
        if let Err(e) = r {
            crate::api::spawn_sync(&app);
            return err(StatusCode::CONFLICT, &e);
        }
    }
    crate::events::acted(&app, &id, "cores");
    crate::api::spawn_sync(&app);
    Json(json!({ "ok": true, "state": cores_state(&app, &id) })).into_response()
}

/// { role: gaming | antifilter | hybrid | panel | iran } — what this server may run (panel and iran: no VPN core, no user). The cores the role does not
/// run stop on the next sync (their own switches are kept and come back with a role that runs them);
/// its Xray and Kanki DNS stop with it when the role does not run them.
async fn role_set(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    let Some(role) = b["role"].as_str().and_then(crate::access::Role::parse) else {
        return err(
            StatusCode::BAD_REQUEST,
            "role: gaming, antifilter, hybrid, panel or iran",
        );
    };
    let nid = match node_of_key(&app, &id) {
        Ok(n) => n,
        Err(r) => return r,
    };
    if let Err(e) = crate::access::role_fits(&nid, role) {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    match app.db.exec(
        "UPDATE nodes SET role=?1 WHERE id=?2",
        &[&role.as_str(), &nid],
    ) {
        Ok(1) => {}
        Ok(_) => return err(StatusCode::NOT_FOUND, "unknown server"),
        Err(_) => {
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the role could not be saved",
            )
        }
    }
    crate::api::spawn_sync(&app);
    Json(json!({ "ok": true, "role": role.as_str(), "denied": role.denied(), "off": crate::cores::off_list(&app, &nid) })).into_response()
}

/// { tiers: ["basic","pro","vip"] } (3.78) — which tiers' accounts this server takes (one at least). A user without
/// their own server list lands only on servers tagged for their tier; their links and files follow on the next sync.
async fn tiers_set(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    let Some(list) = b["tiers"].as_array().filter(|a| a.len() <= 3) else {
        return err(StatusCode::BAD_REQUEST, "tiers: a list of basic, pro, vip");
    };
    let names: Vec<String> = match list
        .iter()
        .map(|x| x.as_str().map(|s| s.to_string()))
        .collect::<Option<Vec<_>>>()
    {
        Some(v) => v,
        None => return err(StatusCode::BAD_REQUEST, "tiers: a list of basic, pro, vip"),
    };
    let stored = match crate::access::tiers_str(&names) {
        Ok(s) => s,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    let nid = match node_of_key(&app, &id) {
        Ok(n) => n,
        Err(r) => return r,
    };
    match app.db.exec(
        "UPDATE nodes SET allowed_tiers=?1 WHERE id=?2",
        &[&stored, &nid],
    ) {
        Ok(1) => {}
        Ok(_) => return err(StatusCode::NOT_FOUND, "unknown server"),
        Err(_) => {
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the tiers could not be saved",
            )
        }
    }
    crate::api::spawn_sync(&app);
    Json(json!({ "ok": true, "allowed_tiers": stored.split(',').collect::<Vec<_>>() }))
        .into_response()
}

/// { core: wg|awg|hy2, on: bool } — one core of this server on or off (stopped, port closed, no links)
async fn core_switch(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    let nid = match node_of_key(&app, &id) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let core = b["core"].as_str().unwrap_or("");
    let on = b["on"].as_bool().unwrap_or(true);
    let role = crate::access::node_role(&app, &nid);
    if on
        && crate::cores::CORES.iter().any(|c| c.0 == core)
        && !crate::access::node_allows(&app, &nid, core)
    {
        return err(StatusCode::CONFLICT, &role.refusal(core));
    }
    if let Err(e) = crate::cores::set(&app, &nid, core, !on) {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    crate::api::spawn_sync(&app);
    Json(json!({ "ok": true, "off": crate::cores::off_list(&app, &nid) })).into_response()
}

/// { on: bool } — the VPN of this server serves users, or nobody (it stays installed)
async fn vpn_switch(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    let nid = match node_of_key(&app, &id) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let on = b["on"].as_bool().unwrap_or(true);
    if app.db.node(&nid).is_none() {
        return err(StatusCode::NOT_FOUND, "unknown server");
    }
    let _ = app.db.exec(
        "UPDATE nodes SET enabled=?1 WHERE id=?2",
        &[&(on as i64), &nid],
    );
    {
        let _edit = tp::servers_edit();
        let mut list = tp::servers(&app);
        if let Some(s) = list.iter_mut().find(|s| s.node == nid) {
            s.vpn = on;
            tp::save_servers(&app, &list);
        }
    }
    crate::api::spawn_sync(&app);
    Json(json!({ "ok": true })).into_response()
}

/// Takes the VPN part off one server and keeps the rest (tunnels, Xray, Kanki DNS): its node leaves the
/// panel and the server stops and removes WireGuard, AmneziaWG and Hysteria2, closes their
/// ports and frees them (the same as deleting a node; the server agent stays)
fn drop_node(app: &Arc<App>, nid: &str) -> Option<String> {
    let n = crate::api::delete_node(app, nid)?;
    let rid = tp::track("node", &n.name, vec![tp::node_step(&n.id, &n.name)]);
    crate::api::spawn_node_removal(app, n);
    Some(rid)
}

async fn drop_vpn(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    if id == "local" {
        return err(StatusCode::BAD_REQUEST, "the panel server keeps its VPN");
    }
    let nid = match node_of_key(&app, &id) {
        Ok(n) => n,
        Err(r) => return r,
    };
    // the server agent must stay: a node with no agent next to it would be deleted whole
    if !tp::servers(&app).iter().any(|s| s.node == nid) {
        return err(
            StatusCode::BAD_REQUEST,
            "this server has no server agent: delete it instead",
        );
    }
    match drop_node(&app, &nid) {
        Some(rid) => Json(json!({ "ok": true, "removal": rid })).into_response(),
        None => err(StatusCode::NOT_FOUND, "unknown server"),
    }
}

/// Removes the whole server, from the panel and from the server itself, online or not. The tunnels that use it go
/// first, on both of their ends: the other server (the Iran one) stops them and closes their ports. Without
/// ?tunnels=1 a server with tunnels answers 409 with their names, so the admin sees what goes along.
async fn remove(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    guard!(app, h, "nodes");
    let with_tunnels = q.get("tunnels").map(|v| v == "1").unwrap_or(false);
    let used = tunnels_of(&id);
    if !used.is_empty() && !with_tunnels {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "error": "tunnels use this server", "tunnels": used })),
        )
            .into_response();
    }
    if !used.is_empty() {
        if let Err(e) = crate::tunnelapi::delete_tunnels(&app, &used).await {
            return err(StatusCode::BAD_GATEWAY, &e);
        }
    }
    match purge_server(&app, &id) {
        Ok(rid) => {
            // the tunnel program's own registration of this server goes too; the server itself is out of the panel
            // already, so a controller that does not answer is only said
            if let Err(e) = crate::tunnelapi::forget_agent(&app, &id).await {
                eprintln!("server {}: its tunnel agent is still registered: {}", id, e);
            }
            Json(json!({ "ok": true, "removal": rid })).into_response()
        }
        Err((code, e)) => err(code, &e),
    }
}

/// The controller's tunnels that start or end at server `id`: [{id, name, other end}]
fn tunnels_of(id: &str) -> Vec<Value> {
    crate::tunnelapi::tunnels()
        .into_iter()
        .filter(|t| t.entry == id || t.exit == id)
        .map(|t| json!({ "id": t.id, "name": t.name, "other": if t.entry == id { t.exit } else { t.entry } }))
        .collect()
}

/// Removes a server from the root: its agent part (tunnels through it, Xray, Kanki DNS, the
/// subscription link), its VPN node (users' server lists,
/// core switches, the second config, direct name, exit country, live sessions, pins) and its reserved
/// ports; the server itself is told to remove everything. Every way of deleting a server ends here.
/// Gives the id of the removal to follow.
pub fn purge_server(app: &Arc<App>, id: &str) -> Result<String, (StatusCode, String)> {
    if id == "local" {
        return Err((
            StatusCode::BAD_REQUEST,
            "the panel server cannot be removed".into(),
        ));
    }
    if let Some(nid) = id.strip_prefix("node:") {
        // a server that is not there (removed already, a mistyped id): nothing is tracked or forgotten
        if app.db.node(nid).is_none() {
            return Err((StatusCode::NOT_FOUND, "unknown server".into()));
        }
        let n = crate::api::delete_node(app, nid);
        crate::twin::forget(app, id);
        let name = n.as_ref().map(|n| n.name.clone()).unwrap_or_default();
        let rid = tp::track(
            "node",
            &name,
            n.iter().map(|n| tp::node_step(&n.id, &n.name)).collect(),
        );
        if let Some(n) = n {
            crate::api::spawn_node_removal(app, n);
        }
        crate::cleanup::forget_server(app, id, &name);
        return Ok(rid);
    }
    let node = tp::servers(app)
        .into_iter()
        .find(|s| s.id == id)
        .map(|s| s.node)
        .unwrap_or_default();
    // what the server has to do: remove everything Kanki installed and itself (its tunnels are the controller's)
    let mut steps = vec![tp::step(app, id, "server", "")];
    let name = steps[0].name.clone();
    tp::delete_server(app, id)?;
    let n = if node.is_empty() {
        None
    } else {
        crate::api::delete_node(app, &node)
    };
    if let Some(n) = &n {
        steps.push(tp::node_step(&n.id, &n.name));
    }
    let rid = tp::track("server", &name, steps);
    if let Some(n) = n {
        crate::api::spawn_node_removal(app, n);
    }
    crate::twin::forget(app, id);
    crate::cleanup::forget_server(app, id, &name);
    Ok(rid)
}

// ------------------------------------------------------------------ downloads for a new server

/// failed download attempts per address: (count, start of the window)
fn dl_fails() -> &'static std::sync::Mutex<HashMap<String, (u32, i64)>> {
    static F: std::sync::OnceLock<std::sync::Mutex<HashMap<String, (u32, i64)>>> =
        std::sync::OnceLock::new();
    F.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// wrong tokens one address may send in `DL_WINDOW` seconds before it is refused for the rest of it
const DL_MAX_FAILS: u32 = 10;
const DL_WINDOW: i64 = 600;

/// 3.85: who may download the panel's program for a new server. The token comes in headers (`X-Kanki-Token`,
/// `X-Kanki-Id`), never in the URL (URLs are logged by every proxy on the way): a join token of a server being
/// installed, the panel's join token, or an agent token of a server that never signed its downloads (one that
/// did signs them from then on: its plain token opens nothing). Wrong tokens are counted per address.
#[allow(clippy::result_large_err)] // the error is the ready axum answer
fn dl_ok(app: &App, h: &HeaderMap) -> Result<(), Response> {
    let ip = crate::util::client_ip(h);
    let t = now();
    {
        let mut f = dl_fails().lock().unwrap_or_else(|e| e.into_inner());
        f.retain(|_, (_, at)| t - *at < DL_WINDOW);
        if f.get(&ip).is_some_and(|(n, _)| *n >= DL_MAX_FAILS) {
            return Err((
                StatusCode::TOO_MANY_REQUESTS,
                "too many wrong tokens: try again later",
            )
                .into_response());
        }
    }
    let hv = |k: &str| {
        h.get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let (id, token) = (hv("x-kanki-id"), hv("x-kanki-token"));
    if dl_token_ok(app, &id, &token) {
        return Ok(());
    }
    let mut f = dl_fails().lock().unwrap_or_else(|e| e.into_inner());
    let e = f.entry(ip).or_insert((0, t));
    e.0 += 1;
    Err((StatusCode::FORBIDDEN, "not allowed").into_response())
}

fn dl_token_ok(app: &App, id: &str, t: &str) -> bool {
    if t.len() < 20 || t.len() > 200 {
        return false;
    }
    if !id.is_empty()
        && tp::servers(app)
            .into_iter()
            .any(|s| s.id == id && !s.signed_dl && crate::util::ct_eq(t, &s.token))
    {
        return true;
    }
    if join_server(app, t).is_some() {
        return true;
    }
    let want = app.db.get("join_token");
    let exp: i64 = app.db.get("join_expires").parse().unwrap_or(0);
    !want.is_empty() && exp > now() && crate::util::ct_eq(t, &want)
}

async fn dl_script() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/x-shellscript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        INSTALL_SH,
    )
        .into_response()
}

/// The panel's own program for a server being installed (GitHub may be filtered there).
/// ?id=&t=&arch= (the agent token, or a join token)
async fn dl_bin(
    State(app): St,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = dl_ok(&app, &h) {
        return r;
    }
    // 3.68: only the two CPU names the installer sends (and only this server's own)
    let arch = q.get("arch").map(|a| a.as_str()).unwrap_or("");
    if !matches!(arch, "x86_64" | "aarch64" | "amd64" | "arm64") {
        return (StatusCode::BAD_REQUEST, "arch: amd64 or arm64").into_response();
    }
    let norm = match arch {
        "amd64" => "x86_64",
        "arm64" => "aarch64",
        a => a,
    };
    if norm != std::env::consts::ARCH {
        return (
            StatusCode::CONFLICT,
            "another CPU type: download from GitHub",
        )
            .into_response();
    }
    // sent from the file in pieces, not read whole for every download
    let file = match crate::util::exe_path() {
        Ok(p) => tokio::fs::File::open(p).await.ok(),
        Err(_) => None,
    };
    let Some(file) = file else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "no binary").into_response();
    };
    let Ok(size) = file.metadata().await.map(|m| m.len()) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "no binary").into_response();
    };
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CONTENT_LENGTH, size.to_string()),
        ],
        crate::apps::file_body(file),
    )
        .into_response()
}

/// The SHA-256 of the panel's own program, kept while the file stays the same (size and change time)
fn own_sum() -> Option<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    static CACHE: std::sync::Mutex<Option<((u64, std::time::SystemTime), String)>> =
        std::sync::Mutex::new(None);
    let p = crate::util::exe_path().ok()?;
    let mut f = std::fs::File::open(p).ok()?;
    let m = f.metadata().ok()?;
    let stamp = (m.len(), m.modified().ok()?);
    if let Some((s, sum)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if *s == stamp {
            return Some(sum.clone());
        }
    }
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let sum = hex::encode(h.finalize());
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((stamp, sum.clone()));
    Some(sum)
}

async fn dl_sum(State(app): St, h: HeaderMap) -> Response {
    if let Err(r) = dl_ok(&app, &h) {
        return r;
    }
    match tokio::task::spawn_blocking(own_sum).await.ok().flatten() {
        Some(s) => format!("{}  kanki-panel\n", s).into_response(),
        None => (StatusCode::INTERNAL_SERVER_ERROR, "no binary").into_response(),
    }
}

/// 3.69: the release signature of the program this panel runs (the installer keeps it for the agents)
async fn dl_sig(State(app): St, h: HeaderMap) -> Response {
    if let Err(r) = dl_ok(&app, &h) {
        return r;
    }
    // only a signature of the very program served at /dl (the file is read and checked off the async workers)
    match tokio::task::spawn_blocking(crate::release::own_signature).await {
        Ok(Some(s)) => ([(header::CONTENT_TYPE, "text/plain")], s).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "no signature").into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(n: &str, p: &'static str, port: u16) -> Use {
        Use {
            node: n.into(),
            proto: p,
            port,
        }
    }

    fn test_app() -> std::sync::Arc<App> {
        use std::collections::HashMap;
        use std::sync::{atomic::AtomicI64, Mutex};
        let dir = std::env::temp_dir().join(format!("kanki-servers-test-{}", rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open(dir.join("kanki.db").to_str().unwrap());
        std::sync::Arc::new(App {
            db,
            env: HashMap::from([("DOMAIN".to_string(), "fi.example.com".to_string())]),
            hy2_allowed: Mutex::new(HashMap::new()),
            limits: Mutex::new(HashMap::new()),
            reported: Mutex::new(HashMap::new()),
            login_fails: Mutex::new(HashMap::new()),
            sync_lock: tokio::sync::Mutex::new(()),
            bot_alive: AtomicI64::new(0),
            http: reqwest::Client::new(),
            http_insecure: reqwest::Client::new(),
            pin_clients: Mutex::new(HashMap::new()),
        })
    }

    /// A dead server moved to a new machine: the same command identity, a fresh join, the same ports;
    /// joining again keeps the node, its cores and ports (no second node, nothing switched off)
    #[tokio::test]
    async fn a_replaced_machine_comes_back_as_the_same_server() {
        use tower::ServiceExt;
        let app = test_app();
        // a session is needed to replace a machine: an API token (even with every scope) is not a login
        let key = crate::util::rand_token(40);
        app.db.exec("INSERT INTO api_tokens(name,hash,prefix,scopes,created,expires) VALUES('t',?1,'kk',?2,?3,?4)", &[&crate::util::sha256_hex(&key), &"admin", &now(), &(now() + 3600)]).unwrap();
        let de = new_server(
            &app,
            "Germany".into(),
            "abroad".into(),
            "de.example.com".into(),
            Some(true),
            true,
        );
        let mut list = tp::servers(&app);
        list.push(de.clone());
        tp::save_servers(&app, &list);
        let info = json!({ "wg_port": "51820", "awg_port": "51821", "hy2_port": "8443" });
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,info,online) VALUES('node-de','Germany','https://de.example.com:2096','de.example.com','t',?1,1)", &[&info.to_string()]).unwrap();
        joined(&app, &de.id, "node-de");
        let _ = crate::cores::set(&app, "node-de", "hy2", false);
        let before = tp::servers(&app)
            .into_iter()
            .find(|s| s.id == de.id)
            .unwrap();
        assert!(before.join.is_empty() && before.node == "node-de");
        let hy2_on = !crate::cores::is_off(&app, "node-de", "hy2");
        // an API token is not enough (the machine's whole identity is handed out)
        let call = |auth: &'static str, body: Value| {
            let app = app.clone();
            let id = de.id.clone();
            async move {
                let r = axum::http::Request::post(format!("/api/servers/{}/replace", id))
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(axum::body::Body::from(body.to_string()))
                    .unwrap();
                let res = crate::api::master_router(app).oneshot(r).await.unwrap();
                let st = res.status();
                let b = axum::body::to_bytes(res.into_body(), 1 << 20)
                    .await
                    .unwrap();
                (
                    st,
                    serde_json::from_slice::<Value>(&b).unwrap_or(Value::Null),
                )
            }
        };
        let bearer: &'static str = Box::leak(format!("Bearer {}", key).into_boxed_str());
        let (st, _) = call(bearer, json!({ "addr": "5.6.7.8" })).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let tok = crate::util::rand_token(40);
        app.db.exec("INSERT INTO sessions(id,username,hash,created,expires,last_seen) VALUES('s1','admin',?1,?2,?3,?2)", &[&crate::util::sha256_hex(&tok), &now(), &(now() + 3600)]).unwrap();
        let auth: &'static str = Box::leak(format!("Bearer {}", tok).into_boxed_str());
        let (st, v) = call(auth, json!({ "addr": "5.6.7.8" })).await;
        assert_eq!(st, StatusCode::OK, "{}", v);
        let cmd = v["command"].as_str().unwrap();
        let s = tp::servers(&app)
            .into_iter()
            .find(|s| s.id == de.id)
            .unwrap();
        assert!(s.replace && !s.join.is_empty() && s.addr == "5.6.7.8");
        assert!(
            cmd.contains(&format!("KANKI_TUNNEL='{}:{}'", s.id, s.token))
                && cmd.contains(&format!("KANKI_JOIN='{}'", s.join))
        );
        assert!(cmd.contains(&format!(
            "KANKI_PORTS='{}'",
            before
                .ports
                .iter()
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join(",")
        )));
        assert!(cmd.contains("KANKI_DOMAIN='de.example.com'"));
        assert_eq!(
            join_server(&app, &s.join).map(|x| x.id),
            Some(de.id.clone())
        );
        // one registration at a time holds the server's token; a failed one gives it back
        let held = claim_join(&app, &s.join).unwrap();
        assert!(claim_join(&app, &s.join).is_none() && join_server(&app, &s.join).is_none());
        give_join_back(&app, &held);
        assert_eq!(claim_join(&app, &s.join).map(|x| x.id), Some(de.id.clone()));
        // the new machine joins: the same node, nothing switched off, the ports kept
        joined(&app, &de.id, "node-de");
        let after = tp::servers(&app)
            .into_iter()
            .find(|s| s.id == de.id)
            .unwrap();
        assert!(
            !after.replace
                && after.join.is_empty()
                && after.node == "node-de"
                && after.ports == before.ports
        );
        assert_eq!(!crate::cores::is_off(&app, "node-de", "hy2"), hy2_on);
        assert_eq!(app.db.nodes().len(), 1);
    }

    /// The cores ticked in «Add server» go in its command and are the ones switched on when it joins
    #[test]
    fn the_chosen_cores_are_switched_on_when_the_server_joins() {
        let app = test_app();
        let mut de = new_server(
            &app,
            "Germany".into(),
            "abroad".into(),
            String::new(),
            Some(true),
            true,
        );
        de.cores = clean_cores(&json!(["awg", "wg", "nope", "ovpn"]));
        assert_eq!(de.cores, vec!["wg", "awg"]);
        let mut list = tp::servers(&app);
        list.push(de.clone());
        tp::save_servers(&app, &list);
        assert!(
            command(&app, &de).ends_with("bash /tmp/kanki-install.sh --cores=wg,awg"),
            "{}",
            command(&app, &de)
        );
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,info,online) VALUES('n1','Germany','https://de.example.com:2096','de.example.com','t','{}',1)", &[]).unwrap();
        joined(&app, &de.id, "n1");
        assert!(
            !crate::cores::is_off(&app, "n1", "wg") && !crate::cores::is_off(&app, "n1", "awg")
        );
        assert!(crate::cores::is_off(&app, "n1", "hy2"));
        // a server from before (no cores chosen): everything off, as it always was; its command is the same
        let old = new_server(
            &app,
            "Old".into(),
            "abroad".into(),
            String::new(),
            Some(true),
            true,
        );
        assert!(!command(&app, &old).contains("--cores"));
        let mut list = tp::servers(&app);
        list.push(old.clone());
        tp::save_servers(&app, &list);
        joined(&app, &old.id, "n2");
        assert!(["wg", "awg", "hy2"]
            .iter()
            .all(|c| crate::cores::is_off(&app, "n2", c)));
    }

    #[test]
    fn a_server_abroad_gets_what_was_ticked_and_one_in_iran_only_the_agent() {
        let app = test_app();
        let add = |loc: &str, vpn: Option<bool>, with: bool| {
            new_server(&app, loc.into(), loc.into(), String::new(), vpn, with)
        };
        // nothing to serve and no VPN core ticked, or in Iran whatever is asked: only the server agent
        for s in [
            add("abroad", Some(false), false),
            add("iran", Some(false), false),
            add("iran", Some(true), true),
        ] {
            assert!(
                s.ports.is_empty() && s.join.is_empty() && !s.vpn && agent_only(&s),
                "{}",
                s.loc
            );
            let cmd = command(&app, &s);
            assert!(
                cmd.contains("KANKI_TUNNEL=")
                    && !cmd.contains("KANKI_JOIN")
                    && !cmd.contains("KANKI_PORTS"),
                "{}",
                s.loc
            );
        }
        // a VPN core ticked abroad: the VPN part comes too
        let full = add("abroad", None, true);
        assert!(
            full.ports.len() == PROTOS.len()
                && !full.join.is_empty()
                && full.vpn
                && !agent_only(&full)
        );
        assert!(command(&app, &full).contains("KANKI_JOIN="));
        // no core can be switched on in Iran later either, by the switch or by «Install VPN»
        let ir = add("iran", None, false);
        tp::save_servers(&app, std::slice::from_ref(&ir));
        let st = cores_state(&app, &ir.id);
        for c in SWITCH_CORES {
            assert_eq!(st["cores"][c]["can"].as_bool(), Some(false), "{}", c);
        }
        assert_eq!(
            ask_vpn_install(&app, &ir.id, true, None, &["wg"])
                .unwrap_err()
                .0,
            StatusCode::CONFLICT
        );
    }

    #[test]
    fn a_core_switched_on_that_is_not_there_gets_a_port_and_keeps_it() {
        let app = test_app();
        let node = |installed: Value| {
            let mut n = app.db.node("n1").unwrap();
            n.info = json!({ "installed": installed }).to_string();
            n
        };
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,info,online) VALUES('n1','DE','https://de.example.com:2096','de.example.com','t','{}',1)", &[]).unwrap();
        crate::cores::all_off(&app, "n1");
        crate::cores::set(&app, "n1", "wg", false).unwrap();
        let n = node(json!(["wg"]));
        assert!(missing_cores(&app, &n, &crate::api::node_info(&n)).is_empty());
        // Hysteria2 switched on: asked for, alone, with a port of its range that stays the same on the next round
        crate::cores::set(&app, "n1", "hy2", false).unwrap();
        let a = missing_cores(&app, &n, &crate::api::node_info(&n));
        assert_eq!(a.keys().collect::<Vec<_>>(), vec!["hy2"]);
        assert!(a["hy2"] >= 8443);
        assert_eq!(missing_cores(&app, &n, &crate::api::node_info(&n)), a);
        let n = node(json!(["wg", "hy2"]));
        assert!(missing_cores(&app, &n, &crate::api::node_info(&n)).is_empty());
        // a server from before 4.0 names none: it is not asked to install anything
        assert!(missing_cores(&app, &n, &json!({})).is_empty());
    }

    #[test]
    fn only_one_port_twice_on_the_same_server_is_a_clash() {
        // the same port on different servers: each its own machine, no clash
        let uses = vec![
            u("local", "wg", 51820),
            u("local", "hy2", 8443),
            u("a", "wg", 51819),
            u("a", "hy2", 8443),
            u("b", "hy2", 8443),
        ];
        assert!(clashes(&uses).is_empty());
        // two cores of one server on one port: a clash
        let c = clashes(&[u("a", "wg", 1), u("a", "awg", 1), u("b", "wg", 1)]);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].0, 1);
        assert_eq!(
            c[0].1,
            vec![("a".to_string(), "wg"), ("a".to_string(), "awg")]
        );
    }

    #[test]
    fn picks_free_ports_per_protocol() {
        let mut t: HashSet<u16> = [51820, 51821, 8443].into_iter().collect();
        assert_eq!(pick(&mut t, "wg"), 51822);
        assert_eq!(pick(&mut t, "awg"), 51823);
        assert_eq!(pick(&mut t, "hy2"), 8444);
        assert_eq!(pick(&mut t, "hy2"), 8445);
    }

    #[test]
    fn the_program_is_given_only_for_a_token_in_the_headers() {
        let app = crate::test_app();
        let tok = "agent-token-0123456789abcdef";
        let srv = |signed_dl: bool| tp::TServer {
            id: "s1".into(),
            token: tok.into(),
            signed_dl,
            ..Default::default()
        };
        tp::save_servers(&app, &[srv(false)]);
        // each case from an address of its own (the failure limit is per address)
        let hdr = |ip: &str, id: &str, t: &str| {
            let mut h = HeaderMap::new();
            h.insert("x-forwarded-for", ip.parse().unwrap());
            if !id.is_empty() {
                h.insert("x-kanki-id", id.parse().unwrap());
            }
            if !t.is_empty() {
                h.insert("x-kanki-token", t.parse().unwrap());
            }
            h
        };
        let code = |r: Result<(), Response>| r.err().map(|r| r.status().as_u16()).unwrap_or(200);
        assert_eq!(code(dl_ok(&app, &hdr("198.51.100.1", "s1", tok))), 200);
        // the token of another server, a wrong one, none, one too short to be a token
        assert_eq!(code(dl_ok(&app, &hdr("198.51.100.2", "s2", tok))), 403);
        assert_eq!(
            code(dl_ok(
                &app,
                &hdr("198.51.100.2", "s1", "agent-token-0123456789abcdeX")
            )),
            403
        );
        assert_eq!(code(dl_ok(&app, &hdr("198.51.100.2", "", ""))), 403);
        assert_eq!(code(dl_ok(&app, &hdr("198.51.100.2", "s1", "short"))), 403);
        // an agent that signs its downloads: its bare token opens nothing any more
        tp::save_servers(&app, &[srv(true)]);
        assert_eq!(code(dl_ok(&app, &hdr("198.51.100.3", "s1", tok))), 403);
        // a join token of the panel, while it is valid
        app.db.set("join_token", "join-token-0123456789abcdef");
        app.db.set("join_expires", &(now() + 600).to_string());
        assert_eq!(
            code(dl_ok(
                &app,
                &hdr("198.51.100.4", "", "join-token-0123456789abcdef")
            )),
            200
        );
        app.db.set("join_expires", &(now() - 1).to_string());
        assert_eq!(
            code(dl_ok(
                &app,
                &hdr("198.51.100.4", "", "join-token-0123456789abcdef")
            )),
            403
        );
        // guessing: refused after DL_MAX_FAILS wrong tokens, the right one too, other addresses not
        for i in 0..DL_MAX_FAILS {
            assert_eq!(
                code(dl_ok(
                    &app,
                    &hdr(
                        "198.51.100.5",
                        "s1",
                        &format!("wrong-token-0123456789-{:04}", i)
                    )
                )),
                403
            );
        }
        tp::save_servers(&app, &[srv(false)]);
        assert_eq!(code(dl_ok(&app, &hdr("198.51.100.5", "s1", tok))), 429);
        assert_eq!(code(dl_ok(&app, &hdr("198.51.100.6", "s1", tok))), 200);
    }

    #[test]
    fn tokens_of_a_server_are_shown_only_to_a_login() {
        let app = crate::test_app();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // an API token with every scope is still no login
        app.db
            .exec("INSERT INTO api_tokens(name,hash,prefix,scopes,created,expires) VALUES('t',?1,'kk',?2,?3,?4)", &[&crate::util::sha256_hex("kk_api_token"), &"admin", &now(), &(now() + 600)])
            .unwrap();
        let with = |t: &str| {
            let mut h = HeaderMap::new();
            h.insert("authorization", format!("Bearer {}", t).parse().unwrap());
            h
        };
        tp::save_servers(
            &app,
            &[tp::TServer {
                id: "s1".into(),
                token: "agent-token-0123456789abcdef".into(),
                ..Default::default()
            }],
        );
        for h in [HeaderMap::new(), with("kk_api_token"), with("not-a-token")] {
            let r = rt.block_on(add(
                State(app.clone()),
                h.clone(),
                Json(json!({ "name": "x", "address": "1.2.3.4" })),
            ));
            assert!(
                matches!(r.status().as_u16(), 401 | 403),
                "add: {}",
                r.status()
            );
            let r = rt.block_on(command_again(State(app.clone()), h, Path("s1".to_string())));
            assert!(
                matches!(r.status().as_u16(), 401 | 403),
                "command again: {}",
                r.status()
            );
        }
        // nothing was added or changed
        assert_eq!(tp::servers(&app).len(), 1);
        assert_eq!(tp::servers(&app)[0].token, "agent-token-0123456789abcdef");
    }

    #[test]
    fn a_refused_port_change_is_a_failure() {
        // the answer per protocol (3.85)
        let v = json!({"ok": true, "status": {"wg": {"ok": true}, "hy2": {"ok": false, "error": "UDP port 8444 is already in use"}}});
        assert_eq!(port_moved(&v, "wg"), Ok(()));
        assert_eq!(
            port_moved(&v, "hy2"),
            Err("UDP port 8444 is already in use".to_string())
        );
        // an older agent: its error list names the protocol, so only that one failed
        let old = json!({"ok": true, "errors": ["hy2: busy"]});
        assert_eq!(port_moved(&old, "wg"), Ok(()));
        assert_eq!(port_moved(&old, "hy2"), Err("hy2: busy".to_string()));
        // a refusal of the whole change, or no answer worth the name: nothing moved
        assert_eq!(
            port_moved(
                &json!({"ok": false, "error": "ports must all be different"}),
                "awg"
            ),
            Err("ports must all be different".to_string())
        );
        assert!(port_moved(&json!({"error": "x"}), "wg").is_err());
        assert!(port_moved(&json!({"ok": false}), "wg").is_err());
        assert!(port_moved(&json!("garbage"), "wg").is_err());
    }

    #[test]
    fn a_clash_on_one_server_is_ended_and_other_servers_are_left() {
        let u = |n: &str, p: &'static str, port: u16| Use {
            node: n.into(),
            proto: p,
            port,
        };
        // the second core of "a" on 51820 moves (it was skipped: `first == u.node`); "b" on the same number stays
        let uses = vec![
            u("a", "wg", 51820),
            u("a", "awg", 51820),
            u("b", "wg", 51820),
        ];
        let mut t: HashSet<u16> = [51820].into_iter().collect();
        let m = plan_moves(&uses, &mut t, None);
        assert_eq!(m.len(), 1, "{:?}", m);
        assert_eq!((m[0].0.as_str(), m[0].1, m[0].2), ("a", "awg", 51820));
        assert!(m[0].3 != 51820 && m[0].3 > 0 && t.contains(&m[0].3));
        // three cores on one port: two move, each to its own port
        let uses = vec![u("a", "wg", 1), u("a", "awg", 1), u("a", "hy2", 1)];
        let mut t: HashSet<u16> = [1].into_iter().collect();
        let m = plan_moves(&uses, &mut t, None);
        assert_eq!(m.len(), 2);
        assert_ne!(m[0].3, m[1].3);
        // only one server asked: the clash on another is left for it
        let uses = vec![
            u("a", "wg", 1),
            u("a", "awg", 1),
            u("b", "wg", 2),
            u("b", "hy2", 2),
        ];
        let m = plan_moves(&uses, &mut HashSet::new(), Some("b"));
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].0, "b");
        // no clash: nothing moves
        assert!(plan_moves(
            &[u("a", "wg", 1), u("a", "awg", 2)],
            &mut HashSet::new(),
            None
        )
        .is_empty());
    }

    #[test]
    fn the_installer_is_built_in() {
        assert!(INSTALL_SH.starts_with("#!/usr/bin/env bash"));
        assert!(INSTALL_SH.contains("KANKI_PORTS"));
    }

    /// a moved server keeps every planned port the new machine does not report, and takes each it does
    #[test]
    fn ports_merge_slot_by_slot() {
        assert_eq!(
            merge_ports(&[51820, 51821, 8443], &[0, 0, 0]),
            vec![51820, 51821, 8443]
        );
        assert_eq!(
            merge_ports(&[51820, 51821, 8443], &[0, 40000, 0]),
            vec![51820, 40000, 8443]
        );
        assert_eq!(merge_ports(&[51820], &[1, 2, 3]), vec![1, 2, 3]);
        assert_eq!(merge_ports(&[], &[]), vec![0; PROTOS.len()]);
    }

    /// an edit with one refused field changes nothing: the tunnel name is not saved before a bad address is refused
    /// Regression: Xray ticked in «Add server» was never installed (no config for a server without an inbound
    /// and a domain, nor while Xray itself was off), while its switch showed on
    #[tokio::test]
    async fn xray_ticked_when_adding_runs_at_once() {
        use tower::ServiceExt;
        let app = crate::test_app();
        let t = crate::auth::test_session(&app);
        let r = axum::http::Request::builder()
            .method("POST")
            .uri("/api/servers")
            .header("authorization", format!("Bearer {}", t))
            .header("content-type", "application/json")
            .header("x-forwarded-for", "203.0.113.72")
            .body(axum::body::Body::from(
                json!({ "name": "Germany", "loc": "abroad", "cores": ["xray", "hy2"] }).to_string(),
            ))
            .unwrap();
        let res = crate::api::master_router(app.clone())
            .oneshot(r)
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        let id = v["id"].as_str().unwrap().to_string();
        assert!(crate::xray::panel::cfg_for(&app, &id).is_some());
        assert_eq!(
            cores_state(&app, &id)["cores"]["xray"]["on"],
            true,
            "the switch shows what runs"
        );
        // switched off from the server: no config, the switch shows off
        crate::access::set_agent_off(&app, &id, "xray", true).unwrap();
        assert!(crate::xray::panel::cfg_for(&app, &id).is_none());
        assert_eq!(cores_state(&app, &id)["cores"]["xray"]["on"], false);
    }

    #[tokio::test]
    async fn a_refused_edit_changes_nothing() {
        use tower::ServiceExt;
        let app = crate::test_app();
        let t = crate::auth::test_session(&app);
        let put = |id: &str, body: Value| {
            let r = axum::http::Request::builder()
                .method("PUT")
                .uri(format!("/api/servers/{}", id))
                .header("authorization", format!("Bearer {}", t))
                .header("content-type", "application/json")
                .header("x-forwarded-for", "203.0.113.71")
                .body(axum::body::Body::from(body.to_string()))
                .unwrap();
            crate::api::master_router(app.clone()).oneshot(r)
        };
        let res = put("local", json!({ "tunnel": { "name": "Finland" }, "addr": "ir.example.com:8443", "name": "New" })).await.unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        assert!(!crate::twin::all(&app).contains_key("local"));
        assert_eq!(app.db.get("tun_local_addr"), "");
        let res = put(
            "local",
            json!({ "tunnel": { "name": "<b>" }, "addr": "ir.example.com" }),
        )
        .await
        .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        assert_eq!(app.db.get("tun_local_addr"), "");
        let res = put("node:n-missing", json!({ "name": "x" })).await.unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        // the same edit with a good address is kept whole
        let res = put(
            "local",
            json!({ "tunnel": { "name": "Finland" }, "addr": "ir.example.com" }),
        )
        .await
        .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            crate::twin::all(&app).get("local").map(|o| o.name.clone()),
            Some("Finland".into())
        );
        assert_eq!(app.db.get("tun_local_addr"), "ir.example.com");
    }

    /// removing a server that is not there answers 404 and tracks nothing
    #[test]
    fn removing_a_missing_node_is_not_found() {
        let app = test_app();
        let before = tp::servers(&app).len();
        match purge_server(&app, "node:n-missing") {
            Err((code, _)) => assert_eq!(code, StatusCode::NOT_FOUND),
            Ok(r) => panic!("a missing node was removed: {}", r),
        }
        assert_eq!(tp::servers(&app).len(), before);
    }
}
