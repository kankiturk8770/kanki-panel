//! What a server runs: its cores, its role, its tiers, and the VPN part itself
use super::*;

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
    let kept = match app.db.read_json::<Vec<u16>>(&key) {
        Ok(v) => v,
        // other ports than the ones it was given would be new ones: nothing is installed this round
        Err(e) => {
            eprintln!(
                "server {}: the ports of its cores are not read: {}",
                n.name, e
            );
            return HashMap::new();
        }
    };
    let mut ports = kept.clone().unwrap_or_default();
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
    if kept.as_ref() != Some(&ports) {
        app.db.save_json(&key, &ports);
    }
    need.into_iter()
        .map(|i| (PROTOS[i].to_string(), ports[i]))
        .collect()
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
        // not marked as done: the next start tries again
        if let Err(e) = crate::cores::set(app, "local", c, !has(c)) {
            eprintln!("cores of this server from the installer: {}: {}", c, e);
            return;
        }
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
pub(super) fn install_lock() -> &'static std::sync::Mutex<()> {
    static L: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(|| std::sync::Mutex::new(()))
}

/// The VPN cores asked to be switched on when the VPN part being installed on agent server `sid` joins
pub(super) fn install_wanted(app: &App, sid: &str) -> Option<Vec<String>> {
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
pub(super) async fn cores_set(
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
pub(super) async fn role_set(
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
pub(super) async fn tiers_set(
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
pub(super) async fn core_switch(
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
pub(super) async fn vpn_switch(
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
    if let Err(e) = app.db.exec(
        "UPDATE nodes SET enabled=?1 WHERE id=?2",
        &[&(on as i64), &nid],
    ) {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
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
