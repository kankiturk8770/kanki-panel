//! Updates of the servers, one by one, and the program they take from the panel
use super::*;

/// (name, version) of every other server that said what it runs
pub(crate) fn versions(app: &App) -> Vec<(String, String)> {
    let sv = servers(app);
    let mut out: Vec<(String, String)> = sv
        .iter()
        .filter_map(|s| agent_state(&s.id).map(|x| (s.name.clone(), x.1)))
        .collect();
    for n in app.db.nodes() {
        if n.id == "local" || sv.iter().any(|s| s.node == n.id) {
            continue;
        }
        let v = crate::api::node_info(&n)["version"]
            .as_str()
            .unwrap_or("")
            .to_string();
        out.push((n.name, v));
    }
    out.retain(|(_, v)| !v.is_empty());
    out
}

/// One server asked to update (Servers > ⋯ > Update): until when it may take the panel's program
pub(super) fn update_one_until(app: &App, sid: &str) -> i64 {
    until_of(app, ONE_KEY, sid)
}

/// The servers asked one by one to take the panel's program: {server id: until}
const ONE_KEY: &str = "tun_update_one";

pub(super) fn until_of(app: &App, key: &str, sid: &str) -> i64 {
    serde_json::from_str::<HashMap<String, i64>>(&app.db.get(key))
        .unwrap_or_default()
        .get(sid)
        .copied()
        .unwrap_or(0)
}

/// Notes under `key` that server `sid` may take a program in the next 15 minutes
pub(super) fn allow_one(app: &App, key: &str, sid: &str) {
    let t = now();
    let mut m: HashMap<String, i64> = serde_json::from_str(&app.db.get(key)).unwrap_or_default();
    m.retain(|_, until| *until > t);
    m.insert(sid.to_string(), t + 900);
    app.db.set(key, &json!(m).to_string());
}

/// Lets one tunnel server (an Iran server too) take the panel's program in the next 15 minutes, and kanki-tunnel's
/// when the one it runs is behind another server's. The answer says how kanki-tunnel went (null = nothing to do)
pub(crate) async fn ask_update_one(app: &App, sid: &str) -> Value {
    allow_one(app, ONE_KEY, sid);
    if !crate::tunnelapi::behind().iter().any(|s| s == sid) {
        return Value::Null;
    }
    match ktupdate::fetch(app).await {
        Ok(_) => {
            ktupdate::open_window_of(app, sid);
            json!({ "ok": true })
        }
        Err(e) => {
            eprintln!("update {}: {}", sid, e);
            json!({ "ok": false, "error": e })
        }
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

/// The panel's own binary for a tunnel agent that was asked to update (same file everywhere)
pub const BINARY_PATH: &str = "/tunnel/binary";

pub(super) async fn agent_binary(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Response {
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
pub(super) async fn agent_kt_binary(
    State(app): St,
    h: HeaderMap,
    raw: axum::body::Bytes,
) -> Response {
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
    let (bytes, sum) = match ktupdate::program(&app, &s.id) {
        Ok(x) => x,
        Err(e) => return err(StatusCode::CONFLICT, &e),
    };
    signed_answer(&s.token, &h, StatusCode::OK, &[("x-sha256", sum)], bytes)
}

/// One click: updates every node, asks every tunnel-only server to update from the panel, then the
/// panel itself. A machine that is both a node and a tunnel server is updated once (through its node).
pub(super) async fn update_all(State(app): St, h: HeaderMap) -> Response {
    // it updates the panel itself too: a login session, like Update › apply (an API token cannot)
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    Json(run_update_all(&app).await).into_response()
}

/// 3.85: the host of a node's address: its name, an IPv4, or an IPv6 without its brackets (`[::1]:8443` was cut
/// at its first ':')
pub(super) fn addr_host(address: &str) -> String {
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
pub(super) async fn host_ips(host: &str) -> Vec<String> {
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

/// "Update all": the nodes, the tunnel servers (they take the panel's binary), then the panel itself. Only the
/// admin's button runs it: nothing updates by itself (4.0).
pub(crate) async fn run_update_all(app: &Arc<App>) -> Value {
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
    // Caddy and Hysteria2 of every server, each when it comes for its next report (the panel's own: `local_loop`)
    let everyone: Vec<String> = servers(&app)
        .into_iter()
        .map(|s| s.id)
        .chain(std::iter::once("local".to_string()))
        .collect();
    upkeep::order(&app, &everyone, "deps", upkeep::now_ms());
    for s in &everyone {
        crate::events::acted(&app, s, "update");
    }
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
            let r = crate::nodecall::remote_post(&a, &n, "/agent/update").await;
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
        panel_msg = match crate::admin::self_update(&app).await {
            Ok(v) => json!(format!("updating to {}", v)),
            Err(e) => json!(format!("failed: {}", e)),
        };
    }
    json!({ "ok": true, "latest": latest, "panel": panel_msg, "nodes": nodes_out, "agents": flagged, "manual": manual, "also_nodes": covered_names, "tunnel": tunnel })
}
