//! A server as a whole: the list, a new one, new hardware, its removal with everything of it
use super::*;

/// The agent server id of node `nid` ("local" for the panel server)
pub(super) fn agent_of(app: &App, nid: &str) -> Option<String> {
    if nid == "local" {
        return Some("local".into());
    }
    tp::servers(app)
        .into_iter()
        .find(|s| s.node == nid)
        .map(|s| s.id)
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
pub(super) fn node_host(n: &Node) -> String {
    let rest = n.address.trim().split("://").last().unwrap_or("");
    let hp = rest.split('/').next().unwrap_or("");
    if let Some(v6) = hp.strip_prefix('[') {
        return v6.split(']').next().unwrap_or("").to_lowercase();
    }
    hp.split(':').next().unwrap_or("").to_lowercase()
}

pub(crate) fn ver_lt(a: &str, b: &str) -> bool {
    crate::admin::newer(b, a)
}

pub(super) async fn list(State(app): St, h: HeaderMap) -> Response {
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
    let kt_old = crate::tunnelapi::behind();
    let kt_behind = |sid: &str| kt_old.iter().any(|s| s == sid);
    let mut out = vec![];
    // "update" of a row: something it runs is older than what the panel can give it (the panel's own program, or a
    // kanki-tunnel behind another server's), and it is there to take it
    // the panel server
    out.push(json!({
        "key": "local", "update": kt_behind("local"), "name": nodes.iter().find(|n| n.id == "local").map(|n| n.name.clone()).unwrap_or_else(|| "Main".into()),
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
        let online = at > 0 && t - at < 20;
        // only an older agent is offered the panel's version (a newer one is never moved back)
        let can_update = online && !ver.is_empty() && ver_lt(&ver, crate::VERSION);
        out.push(json!({
            "key": s.id, "update": can_update || (online && kt_behind(&s.id)), "name": s.name, "local": false, "main": tp::main_of(app, &s.id), "cdn": s.cdn,
            "loc": locs.get(&s.id).map(|x| x.0.clone()).unwrap_or_default(), "cc": cc,
            "agent": { "id": s.id, "online": online, "last_seen": at, "version": ver.clone(), "ip": ip, "addr": s.addr,
                       "can_setup": !ver.is_empty() && !ver_lt(&ver, SETUP_FROM),
                       // the machine itself (Iran servers too, with no VPN part) and one-tap update from the panel
                       "stats": tp::agent_stats(&s.id),
                       // 3.71: what listens on it now (Ports page; an Iran server without a VPN part too)
                       "listen": listen_json(&s.id),
                       "can_update": can_update },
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
        let ver = crate::api::node_info(n)["version"]
            .as_str()
            .unwrap_or("")
            .to_string();
        out.push(json!({
            "key": format!("node:{}", n.id), "name": n.name, "local": false,
            "update": n.online && !ver.is_empty() && ver_lt(&ver, crate::VERSION),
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

pub(super) fn clean_loc(v: &str) -> String {
    if v == "iran" || v == "abroad" {
        v.into()
    } else {
        String::new()
    }
}

pub(super) fn clean_domain(d: &str) -> String {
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
pub(super) fn new_server(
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
pub(super) fn agent_only(s: &TServer) -> bool {
    s.node.is_empty() && s.join.is_empty()
}

/// { name, loc: iran|abroad, domain?, vpn? } -> a new server and the one command for it
pub(super) async fn add(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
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
pub(super) async fn upkeep(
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
pub(super) async fn update_one(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "admin");
    if !tp::servers(&app).iter().any(|s| s.id == id) {
        return err(StatusCode::NOT_FOUND, "unknown server");
    }
    crate::events::acted(&app, &id, "update");
    let tunnel = tp::ask_update_one(&app, &id).await;
    Json(json!({ "ok": true, "version": crate::VERSION, "tunnel": tunnel })).into_response()
}

/// { addr }: this server moves to a new machine (the old one died, or its IP was filtered). Gives the
/// same command with a fresh join token: run on the new machine, the agent comes back as this server
/// (its tunnels, Xray, Kanki DNS and the subscription relay come back by themselves)
/// and its VPN part re-registers as the same node (same cores, ports and users; SSL is taken again for
/// its domain). `addr` is the new IP or domain other servers dial ("" = the address it reports from).
pub(super) async fn replace_machine(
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

pub(super) const BAD_ADDR: &str =
    "server address: a domain or IP only, without port, space or / (like ir.example.com)";

/// The end of a server's change: the tunnels dialed at its old main or CDN address get the new one (`was` = both
/// before)
pub(super) async fn addresses_moved(app: &App, id: &str, was: (String, String)) -> Response {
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
pub(super) async fn complete(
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
        let r = crate::nodecall::remote_post_json(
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

/// The VPN node of a server key ("local", "node:<id>" or an agent server linked to a node)
#[allow(clippy::result_large_err)] // the error is the ready axum answer (404/400)
pub(crate) fn node_of_key(app: &App, id: &str) -> Result<String, Response> {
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

/// Takes the VPN part off one server and keeps the rest (tunnels, Xray, Kanki DNS): its node leaves the
/// panel and the server stops and removes WireGuard, AmneziaWG and Hysteria2, closes their
/// ports and frees them (the same as deleting a node; the server agent stays)
pub(super) fn drop_node(app: &Arc<App>, nid: &str) -> Option<String> {
    let n = crate::api::delete_node(app, nid)?;
    let rid = tp::track("node", &n.name, vec![tp::node_step(&n.id, &n.name)]);
    crate::api::spawn_node_removal(app, n);
    Some(rid)
}

pub(super) async fn drop_vpn(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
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
pub(super) async fn remove(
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
pub(super) fn tunnels_of(id: &str) -> Vec<Value> {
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
