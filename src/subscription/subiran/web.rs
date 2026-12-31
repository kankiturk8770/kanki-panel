//! The switch of the page, and what is checked before it turns on
use super::*;

/// TCP ports already used on server `sid`: port 80 (the SSL check), this link's own local ports and everything else
/// the port book has there. A program that listens there now is named by `port_busy` instead (this link's own listener
/// is one of them).
pub(super) fn taken_ports(app: &App, sid: &str) -> Vec<u16> {
    use crate::ports::Kind;
    let own = settings(app).tunnel_id;
    let mut v = vec![80, LOCAL_PORT, LOCAL_TLS_PORT];
    v.extend(
        crate::ports::book(app)
            .iter()
            .filter(|h| h.server == sid && !h.udp && h.kind != Kind::Program)
            .filter(|h| !(h.kind == Kind::Tunnel && h.id == own))
            .map(|h| h.port),
    );
    v.sort_unstable();
    v.dedup();
    v
}

/// Held across every read-change-write of `sub_iran` (the admin's change, a server removed, the listener
/// reported ready): none of them writes back a copy another one changed meanwhile
pub(super) fn edit() -> &'static Mutex<()> {
    static L: Mutex<()> = Mutex::new(());
    &L
}

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/api/sub-iran", get(get_cfg).put(put_cfg))
        .route("/.well-known/acme-challenge/:token", get(acme_challenge))
}

pub(super) async fn get_cfg(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    let s = settings(&app);
    let names = crate::agents::server_names(&app);
    let locs = crate::agents::server_locs(&app);
    let mut agents: Vec<Value> = names
        .iter()
        .map(|(k, v)| json!({ "id": k, "name": v, "ip": crate::agents::seen_ip(k).unwrap_or_default(), "loc": locs.get(k).map(|x| x.0.clone()).unwrap_or_default(), "cdn": crate::agents::cdn_of(&app, k) }))
        .collect();
    agents.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let status = last_status()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&s.server)
        .cloned()
        .unwrap_or(Value::Null);
    let snap = crate::tunnelapi::snapshot();
    let route = snap
        .routes
        .iter()
        .find(|r| !s.tunnel_id.is_empty() && r.id == s.tunnel_id);
    let tunnel = match (on(&s), route) {
        (false, _) => "",
        (true, Some(r)) if r.up => "up",
        (true, Some(_)) => "down",
        // not on the controller yet: no controller set, or the Iran server or the panel is not its agent
        (true, None) => "missing",
    };
    // each end's kanki-tunnel agent on the controller: null = not enrolled there yet
    let now = crate::util::now();
    let agent = |id: &str| {
        snap.agents
            .iter()
            .find(|a| a.id == id)
            .map(|a| json!({ "enrolled": a.enrolled, "online": a.online(now) }))
    };
    let detail = if tunnel == "down" || tunnel == "missing" {
        json!({
            "port": s.tunnel_port,
            "udp": s.way.udp(),
            "dial": way::address(&app, &s).unwrap_or_default(),
            "iran": route.map(|r| r.entry_status.clone()).unwrap_or(Value::Null),
            "panel": route.map(|r| r.exit_status.clone()).unwrap_or(Value::Null),
            "iran_agent": agent(&crate::tunnelapi::agent_id(&s.server)),
            "panel_agent": agent(crate::tunnelapi::PANEL_AGENT),
            "configured": crate::tunnelapi::client::settings(&app).is_set(),
            "controller": snap.error,
        })
    } else {
        Value::Null
    };
    Json(json!({
        "server": s.server, "domain": s.domain, "port": if s.port == 0 { DEFAULT_PORT } else { s.port }, "ready": s.ready,
        "link": if on(&s) { link_base(&s.domain, s.port) } else { String::new() },
        "agents": agents, "status": status, "tunnel": tunnel, "tunnel_detail": detail,
        // 3.72: "passthrough" (zero-knowledge), "acme" (the panel is taking its certificate) or "terminate" (HMAC)
        "mode": mode(&s),
        // 4.6.9: how the tunnel goes: as it was chosen, the port in use, and the panel server's addresses to choose from
        "way": s.way, "tunnel_port": s.tunnel_port,
        "panel": { "main": crate::agents::main_of(&app, "local"), "cdn": crate::agents::cdn_of(&app, "local") },
        // the share the tunnel lost when it measured itself last, within the minute: it can be «up» and carry nothing. Not
        // the controller's verdict: that is of the last ten minutes, so it still tells the way before the one just chosen
        "loss": route
            .filter(|r| r.up && r.entry == crate::tunnelapi::agent_id(&s.server) && r.quality["at"].as_i64() > Some(s.measured))
            .and_then(|r| r.quality["loss"].as_f64()),
        "tunnel_error": *not_applied().lock().unwrap_or_else(|e| e.into_inner()),
    }))
    .into_response()
}

pub(super) async fn put_cfg(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "settings");
    let _g = edit().lock().unwrap_or_else(|e| e.into_inner());
    let mut s = settings(&app);
    let was = s.clone();
    let server = b["server"].as_str().unwrap_or("").trim().to_string();
    let raw = b["domain"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let domain = raw
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();
    // empty = off
    if server.is_empty() || domain.is_empty() {
        save(&app, &switched_off(s));
        app.db.del(CERT_WARNED);
        crate::tunnelapi::wake();
        return Json(json!({ "ok": true })).into_response();
    }
    if !crate::agents::server_names(&app).contains_key(&server) {
        return err(
            StatusCode::BAD_REQUEST,
            "pick a tunnel server (add it first in Servers with its one-line install command)",
        );
    }
    if domain.len() > 253 || !crate::certbot::valid_domain(&domain) {
        return err(StatusCode::BAD_REQUEST, "Write a domain like sub.example.com (English letters; use the punycode form for a Persian domain)");
    }
    let port = b["port"]
        .as_u64()
        .or_else(|| b["port"].as_str().and_then(|p| p.trim().parse().ok()))
        .unwrap_or(DEFAULT_PORT as u64);
    if !(1..=65535).contains(&port) {
        return err(
            StatusCode::BAD_REQUEST,
            "the port is a number from 1 to 65535",
        );
    }
    let port = port as u16;
    let taken = taken_ports(&app, &server);
    if taken.contains(&port) || port == LOCAL_PORT {
        return err(StatusCode::BAD_REQUEST, &format!("port {} is already used on that server (another tunnel or the SSL check on port 80); pick another one", port));
    }
    // the hidden tunnel listens on that server's port now
    if way::listens(&s) == server && !s.way.udp() && s.tunnel_port != 0 && port == s.tunnel_port {
        return err(
            StatusCode::BAD_REQUEST,
            &format!(
                "port {} is used by this link's own hidden tunnel on that server; pick another one",
                port
            ),
        );
    }
    let changed = s.server != server || s.domain != domain || s.port != port;
    // live: a program on that server already listens there (the subscription listener itself does not count)
    if s.server != server || s.port != port {
        if let Some(e) = crate::agents::port_busy(&app, &server, port, false, &[]) {
            return err(StatusCode::CONFLICT, &e);
        }
    }
    // { way }: how the tunnel to the panel goes (an older page does not send it: it stays)
    if !b["way"].is_null() {
        s.way = match way::Way::read(&b["way"]) {
            Ok(w) => w,
            Err(e) => return err(StatusCode::BAD_REQUEST, &e),
        };
    }
    if s.token.is_empty() {
        s.token = sha256_hex(&rand_token(40))[..40].to_string();
    }
    s.server = server;
    s.domain = domain;
    s.port = port;
    if changed {
        s.ready = false;
    }
    if let Err(e) = way::address(&app, &s) {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    s.tunnel_port = match way::port_for(&app, &s) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::CONFLICT, &e),
    };
    if s.server != was.server {
        s.measured = 0;
    } else if (&s.way, s.tunnel_port, &s.domain) != (&was.way, was.tunnel_port, &was.domain) {
        let snap = crate::tunnelapi::snapshot();
        let last = snap.routes.iter().find(|r| r.id == s.tunnel_id);
        s.measured = last
            .and_then(|r| r.quality["at"].as_i64())
            .unwrap_or(s.measured);
    }
    save(&app, &s);
    crate::tunnelapi::wake();
    Json(json!({ "ok": true })).into_response()
}
