//! What a server reports, and how the panel knows it is that server
use super::*;

#[derive(Clone, Default)]
pub(super) struct Seen {
    pub(super) at: i64,
    pub(super) version: String,
    pub(super) ip: String,
    /// the firewall ports Kanki opened here, and the open ones nothing uses (see `fw::report`)
    pub(super) fw: Value,
    /// every port listened on from outside: [[port, udp, program, unit], ...] (Null = older agent)
    pub(super) listen: Value,
    /// the VPN install the panel asked for: {state, code, tail} (Null = none)
    pub(super) setup: Value,
    /// CPU, memory, disk, uptime and sockets of the machine (`admin::node_stats`; Null = older agent)
    pub(super) stats: Value,
}

pub(super) fn seen() -> &'static Mutex<HashMap<String, Seen>> {
    static S: OnceLock<Mutex<HashMap<String, Seen>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The last warnings and errors each agent reported (server id -> [{ts, p, u, m}])
pub(super) fn agent_logs() -> &'static Mutex<HashMap<String, Value>> {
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

/// What this server had reported goes with its logs
pub(crate) fn forget_logs(sid: &str) {
    agent_logs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(sid);
}

/// The machine stats a server last sent (Null = none yet, or an older agent)
pub(crate) fn agent_stats(sid: &str) -> Value {
    seen()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(sid)
        .map(|x| x.stats.clone())
        .unwrap_or(Value::Null)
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

/// The address to remember for a node: keep the real one we already have when a new report arrives
/// with no usable source IP (empty or loopback), so a node's tunnels are not restarted for nothing.
pub(super) fn sticky_ip(prev: &str, fresh: &str) -> String {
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

/// 4.6.1: `signed_json`, sealed with the server's token when its agent says that it opens that: through the panel's CDN
/// address the CDN opens the TLS, and the answer holds every Xray user's key. The report that asks for it is signed, so
/// nobody on the way takes the wish out of it.
fn sealed_json(token: &str, h: &HeaderMap, v: &Value) -> Response {
    let plain = serde_json::to_vec(v).unwrap_or_default();
    let sealed = crate::sign::nonce_of(h)
        .and_then(|n| crate::sign::seal_body(token, crate::sign::Way::Reply, &n, &plain));
    let Some(sealed) = sealed else {
        return err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "the answer could not be sealed",
        );
    };
    signed_answer(
        token,
        h,
        StatusCode::OK,
        &[
            ("content-type", "application/octet-stream".to_string()),
            (crate::sign::ENC, crate::sign::ENC_V1.to_string()),
        ],
        sealed,
    )
}

/// GET /api/tunnels/servers/:id/health: what the server's agent said last: when, its version, each tunnel
/// (links, error), the firewall and the machine, and what needs a look
pub(super) async fn server_health(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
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

/// Server `id` signs its reports from now on: unsigned ones are refused for it
pub(super) fn mark_signed(app: &App, id: &str) {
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

/// How a server agent names the VPN node on its machine without sending the node's key
pub(crate) fn node_key_digest(token: &str) -> String {
    util::sha256_hex(&format!("kanki-node-key|{}", token))
}

/// The VPN part server `s` reports (`digest` of its node's key) is of no node of this panel, and none is being
/// installed there: it is a leftover
pub(super) fn node_unknown(app: &App, s: &TServer, digest: &str) -> bool {
    if digest.is_empty() || (!s.join.is_empty() && s.join_exp > now()) {
        return false;
    }
    match app.db.read_nodes() {
        Ok(l) => !l
            .iter()
            .any(|n| !n.token.is_empty() && util::ct_eq(&node_key_digest(&n.token), digest)),
        Err(e) => {
            eprintln!("server {}: its VPN part is left as it is: {}", s.name, e);
            false
        }
    }
}

/// The path a server agent signs its report for (the same behind any proxy or CDN)
pub const REPORT_PATH: &str = "/tunnel/agent";

/// Public: a server agent reports (version, firewall, listeners, Xray, stats) and gets what it should run. The report is signed with
/// the server's token (3.65, `sign`); an agent from before sends the bare token in the body, which is
/// taken only until that server has once sent a signed report.
pub(super) async fn agent_report(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Response {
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
                note_gone(&app, &id);
                return (StatusCode::GONE, "this server is not in the panel any more")
                    .into_response();
            };
            if crate::sign::is_signed(&h) {
                if let Err(r) = crate::sign::verify(&tok, &h, "POST", REPORT_PATH, &raw, now()) {
                    return err(StatusCode::UNAUTHORIZED, r.text());
                }
                note_gone(&app, &id);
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
            note_gone(&app, &id);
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
                fw: firewall::clean(&b["fw"]),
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
    // what this server should run cannot be read now: it gets no answer and keeps what it runs (told "off" instead, it
    // removed its Xray or its subscription listener)
    let (xray, subsrv) = match crate::xray::panel::cfg_for(&app, &id)
        .and_then(|x| Ok((x, crate::subiran::cfg_for(&app, &id)?)))
    {
        Ok(v) => v,
        Err(e) => {
            eprintln!("server {}: its report is not answered: {}", s.name, e);
            return err(
                StatusCode::SERVICE_UNAVAILABLE,
                "the panel cannot read its settings now",
            );
        }
    };
    let xray_force = crate::xray::panel::take_repair(&id);
    let xray = match xray {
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
    let fw_close = firewall::fw_closes()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id)
        .unwrap_or_default();
    let (fw_guard, fw_confirm) = firewall::guard_answer(&app, &id, &b["fw"]["guard"]);
    let fw_fresh = firewall::guard_fresh()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id);
    // the VPN part of this machine, when the admin asked for it (sent until the agent says it started)
    let setup = crate::servers::setup_for(&app, &s, &b["setup"]);
    let (xray_block, xray_drop) = (
        crate::xray::panel::closed_on(&id),
        crate::xray::panel::drops_on(&id),
    );
    // "tunnels": [] stops the tunnels an agent from before 4.0 still runs (they moved to kanki-tunnel)
    let answer = json!({ "tunnels": [], "node_unknown": node_unknown(&app, &s, b["node"].as_str().unwrap_or("")), "update": update, "xray": xray, "xray_block": xray_block, "xray_drop": xray_drop, "subsrv": subsrv, "free": free, "ssl_retry": ssl_retry, "fw_close": fw_close, "fw_guard": fw_guard, "fw_confirm": fw_confirm, "fw_fresh": fw_fresh, "setup": setup, "kt": ktupdate::wanted(&app), "upkeep": upkeep::orders_for(&app, &id, upkeep::now_ms()), "panel": crate::servers::panel_url(&app), "panel_alt": crate::cdn::url(&app).into_iter().collect::<Vec<_>>() });
    if b["seal"].as_bool() == Some(true) && crate::sign::is_signed(&h) {
        sealed_json(&s.token, &h, &answer)
    } else {
        signed_json(&s.token, &h, StatusCode::OK, &answer)
    }
}
