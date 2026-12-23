//! Servers added, changed and deleted from the page
use super::*;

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
        // a test does not look at the machine it happens to run on
        return (!cfg!(test)).then(crate::certbot::listeners);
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
pub(crate) fn holder_name(prog: &str, unit: &str) -> String {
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

pub(super) async fn server_add(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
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

pub(super) async fn server_edit(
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
pub(super) fn frees() -> &'static Mutex<HashMap<String, Vec<String>>> {
    static S: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Servers asked to try SSL again at once (sent with their next report)
pub(super) fn ssl_retries() -> &'static Mutex<std::collections::HashSet<String>> {
    static S: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// Runs `f` off the async workers; a task that could not finish is logged
pub(super) async fn blocking<F: FnOnce() + Send + 'static>(what: &str, f: F) {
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

pub(super) async fn server_ssl_retry(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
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

/// { units: ["caddy.service"] } (Health › Free the ports)
pub(super) async fn server_free_ports(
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

pub(super) async fn server_del(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    let st = step(&app, &id, "server", "");
    match delete_server(&app, &id) {
        Ok(()) => {
            Json(json!({ "ok": true, "removal": track("server", &st.name.clone(), vec![st]) }))
                .into_response()
        }
        Err((code, e)) => err(code, &e),
    }
}

/// Removes an agent server from the panel. Its agent sees it is gone, removes what Kanki installed
/// (Xray, subscription listener), closes the firewall ports it opened and uninstalls itself. Refused while
/// tunnels of the controller still use it (`servers::remove` deletes them first).
pub(crate) fn delete_server(app: &App, id: &str) -> Result<(), (StatusCode, String)> {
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
    if !used.is_empty() {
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
    gone(firewall::fw_closes());
    agent_logs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id);
    ssl_retries()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id);
    firewall::guard_watch()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id);
    firewall::guard_fresh()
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
