//! The panel's servers and their agents: the server registry (`TServer`), what each agent reports (version,
//! firewall, listeners, machine stats), the firewall guard, updates and server removals. Tunnels are not here:
//! they live on the kanki-tunnel controller (`crate::tunnelapi`).
pub mod agent;
pub mod firewall;
pub mod ktupdate;
pub mod upkeep;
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

mod edit;
mod removal;
mod report;
#[cfg(test)]
mod tests;
mod update;

pub use edit::*;
pub use removal::*;
pub use report::*;
pub use update::*;

type St = State<Arc<App>>;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct TServer {
    pub id: String,
    pub name: String,
    pub token: String,
    /// address other servers dial (domain or IP); empty = the IP the agent was seen from
    pub addr: String,
    /// 4.0: the domain behind a CDN (Cloudflare's orange cloud) that leads to this server ("" = none). The one place it
    /// is kept: Xray's CDN links and a tunnel that goes through the CDN both take it from here
    pub cdn: String,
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

fn load<T: for<'de> Deserialize<'de>>(app: &App, key: &str) -> Vec<T> {
    serde_json::from_str(&app.db.get(key)).unwrap_or_default()
}

pub(crate) fn servers(app: &App) -> Vec<TServer> {
    load(app, "tun_servers")
}

/// `servers` for a caller that must not take a list that cannot be read for «no server»
pub(crate) fn read_servers(app: &App) -> Result<Vec<TServer>, String> {
    let key = "tun_servers";
    if app.db.stored(key)?.is_none() {
        return Ok(vec![]);
    }
    serde_json::from_str(&app.db.get(key)).map_err(|e| format!("the server list: {}", e))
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

/// The panel server's name: the one the admin gave it in Servers (its node), else the installer's
pub(crate) fn local_name(app: &App) -> String {
    app.db
        .node("local")
        .map(|n| n.name)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| app.env.get("LOCAL_NAME").cloned())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Main".into())
}

/// The setting that keeps the panel server's own CDN domain (the others keep theirs in the server list)
const LOCAL_CDN: &str = "local_cdn";

/// The CDN domain of server `sid` ("" = none)
pub(crate) fn cdn_of(app: &App, sid: &str) -> String {
    if sid == "local" {
        return app.db.get(LOCAL_CDN);
    }
    servers(app)
        .into_iter()
        .find(|s| s.id == sid)
        .map(|s| s.cdn)
        .unwrap_or_default()
}

/// Sets the CDN domain of server `sid` (checked by the caller: `clean_cdn`)
pub(crate) fn set_cdn(app: &App, sid: &str, cdn: &str) {
    if sid == "local" {
        app.db.set(LOCAL_CDN, cdn);
        return;
    }
    let _edit = servers_edit();
    let mut list = servers(app);
    if let Some(s) = list.iter_mut().find(|s| s.id == sid && s.cdn != cdn) {
        s.cdn = cdn.to_string();
        save_servers(app, &list);
    }
}

/// A CDN domain as typed: a domain name, never an IP, and not one of the server's own addresses (a name behind the CDN
/// carries neither REALITY nor plain TCP nor UDP)
pub(crate) fn clean_cdn(v: &str, own: &[&str]) -> Result<String, String> {
    let d = v.trim().trim_matches('.').to_ascii_lowercase();
    if d.is_empty() {
        return Ok(d);
    }
    if d.parse::<std::net::IpAddr>().is_ok() || !d.contains('.') || !crate::twin::valid_host(&d) {
        return Err(
            "the CDN address must be a domain (like cdn.example.com), not an IP".to_string(),
        );
    }
    if own
        .iter()
        .any(|o| d.eq_ignore_ascii_case(o.trim().trim_matches('.')))
    {
        return Err("the CDN domain must be another domain than the server's own (else REALITY and TCP break)".to_string());
    }
    Ok(d)
}

/// The main address of server `sid`: the one written for it, its VPN part's, its domain, or the IP it reports from
pub(crate) fn main_of(app: &App, sid: &str) -> String {
    let h = host_of(app, sid);
    if sid == "local" {
        return h;
    }
    let Some(s) = servers(app).into_iter().find(|s| s.id == sid) else {
        return h;
    };
    if !s.addr.trim().is_empty() {
        return s.addr.trim().to_string();
    }
    let node = app
        .db
        .node(&s.node)
        .filter(|n| n.endpoint_mode != "panel")
        .map(|n| n.endpoint.trim().to_string())
        .unwrap_or_default();
    [node, s.domain.trim().to_string(), h]
        .into_iter()
        .find(|x| !x.is_empty())
        .unwrap_or_default()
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

/// The addresses of this panel's own servers, as far as they are known: what comes from one of them came through a tunnel or
/// a relay there, never from a user's device. Names are not looked up here: the address each server was seen at, and the
/// one `exitgeo` found for its name, stand for them.
pub(crate) fn own_ips(app: &App) -> std::collections::HashSet<std::net::IpAddr> {
    use crate::api::host_part;
    let mut v = vec![host_of(app, "local")];
    for s in servers(app) {
        v.extend(seen_ip(&s.id));
        v.push(s.addr);
    }
    for n in app.db.nodes() {
        v.extend([n.address, n.endpoint]);
    }
    for a in &crate::tunnelapi::snapshot().agents {
        v.extend([a.addr.clone(), a.seen_ip.clone()]);
    }
    v.extend(crate::exitgeo::ips(app));
    v.iter()
        .filter_map(|h| host_part(h).parse::<std::net::IpAddr>().ok())
        .map(|ip| ip.to_canonical())
        .collect()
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
        "host": host_of(app, "local"), "main": main_of(app, "local"), "cdn": cdn_of(app, "local"), "online": true, "last_seen": t, "version": crate::VERSION,
        "loc": loc("local").0, "loc_guess": loc("local").1, "cc": cc_of("local"),
    })];
    for s in servers(app) {
        let x = sn.get(&s.id).cloned().unwrap_or_default();
        v.push(json!({
            "id": s.id, "name": s.name, "local": false, "addr": s.addr, "host": host_of(app, &s.id), "main": main_of(app, &s.id), "cdn": s.cdn,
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
        .route("/api/removals/:id", get(removal_get))
        .route("/tunnel/agent", post(agent_report))
        .route("/tunnel/binary", post(agent_binary))
        .route(ktupdate::KT_PATH, post(agent_kt_binary))
        .route("/api/update-all", post(update_all))
        .merge(firewall::router())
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
        let (fw_want, fw_confirm) = firewall::guard_answer(&app, "local", &g);
        let fw_fresh = firewall::guard_fresh()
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
        // what the admin ordered for the panel's own server
        let orders = upkeep::orders_for(&app, "local", upkeep::now_ms());
        if orders.as_object().is_some_and(|o| !o.is_empty()) {
            blocking("upkeep", move || upkeep::obey(&orders)).await;
        }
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
