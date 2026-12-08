//! The panel's tunnel pages: what the controller holds (from the panel's copy) and the admin's changes passed on
//! to it. Entry and exit are panel server ids here and agent ids at the controller.
use super::client::{self, ApiCfg, Client};
use super::{agent_id, snapshot, Agent};
use crate::api::err;
use crate::guard;
use crate::App;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::sync::Arc;

type St = State<Arc<App>>;

/// The fields of a tunnel the panel passes on (the controller checks each one and refuses any other)
const TUNNEL_FIELDS: &[&str] = &[
    "name",
    "entry",
    "exit",
    "kind",
    "mode",
    "transport",
    "port",
    "conns",
    "tcp",
    "udp",
    "target",
    "sni",
    "host",
    "path",
    "dial",
    "bind",
    "frag",
    "fec",
    "dup",
    "enabled",
    "awg",
    "fwd",
];
/// A tunnel or agent id as the controller makes them
const MAX_ID: usize = 32;

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/api/tunnels", get(list).post(add))
        .route("/api/tunnels/:id", put(edit).delete(del))
        .route("/api/tunnels/agents/:sid/join", post(join))
        .route("/api/tunnels/agents/:sid", axum::routing::delete(agent_del))
        .route("/api/tunnel-api", get(cfg_get).put(cfg_put))
}

fn id_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_ID
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// The panel servers a tunnel may start or end at: the panel itself and every server
fn known_server(app: &App, sid: &str) -> bool {
    sid == "local" || crate::agents::server_names(app).contains_key(sid)
}

fn client_or_409(app: &App) -> Result<Client, Response> {
    match Client::of(app) {
        Ok(Some(c)) => Ok(c),
        Ok(None) => Err(err(
            StatusCode::CONFLICT,
            "the tunnel controller is not set (Settings › Tunnel controller)",
        )),
        Err(e) => Err(err(StatusCode::CONFLICT, &e)),
    }
}

/// Answers with the controller's own status and text; a network failure is 502
fn pass(r: Result<(u16, Value), String>) -> Response {
    match r {
        Ok((st, v)) => {
            let code = StatusCode::from_u16(st).unwrap_or(StatusCode::BAD_GATEWAY);
            if code.is_success() {
                (code, Json(v)).into_response()
            } else {
                err(code, &client::error_of(st, &v))
            }
        }
        Err(e) => err(StatusCode::BAD_GATEWAY, &e),
    }
}

async fn list(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    let s = snapshot();
    let now = crate::util::now();
    // the panel's server rows, each with its kanki-tunnel agent (None = not enrolled on the controller)
    let mut servers: Vec<Value> = crate::agents::servers_json(&app)
        .into_iter()
        .map(|mut v| {
            let sid = v["id"].as_str().unwrap_or("").to_string();
            let a: Option<&Agent> = s.agents.iter().find(|a| a.id == agent_id(&sid));
            v["agent"] = json!(a.map(|a| json!({
                "enrolled": a.enrolled, "online": a.seen_at > 0 && now - a.seen_at <= super::ONLINE_SECS,
                "version": a.version, "seen_ip": a.seen_ip, "join_exp": a.join_exp, "seen_at": a.seen_at,
            })));
            v
        })
        .collect();
    // the panel's own server first, then by name
    servers.sort_by(|a, b| {
        (a["local"] != json!(true), a["name"].as_str())
            .cmp(&(b["local"] != json!(true), b["name"].as_str()))
    });
    Json(json!({
        "configured": client::settings(&app).is_set(),
        "at": s.at, "error": s.error,
        "tunnels": rows(&s), "routes": s.routes, "servers": servers,
    }))
    .into_response()
}

/// The tunnels for the pages (the map, the list): each with its state ("off", "up", "partial" while not every link
/// is up, "down") and what its two ends report
fn rows(s: &super::Snapshot) -> Vec<Value> {
    s.tunnels
        .iter()
        .map(|t| {
            let r = s.routes.iter().find(|r| r.id == t.id);
            let es = r.map(|r| r.entry_status.clone()).unwrap_or(Value::Null);
            let links = es["links"].as_u64().unwrap_or(0);
            let want = es["want"].as_u64().unwrap_or(0).max(1);
            let state = match r {
                _ if !t.enabled => "off",
                Some(r) if r.up && links >= want => "up",
                Some(r) if r.up => "partial",
                _ => "down",
            };
            let mut v = json!(t);
            v["state"] = json!(state);
            v["entry_status"] = es;
            v["exit_status"] = r.map(|r| r.exit_status.clone()).unwrap_or(Value::Null);
            v["judged"] = json!(r.map(|r| r.judged.clone()).unwrap_or_default());
            v
        })
        .collect()
}

/// The admin's tunnel as the controller takes it: known fields only, ends translated to agent ids
fn to_controller(app: &App, b: &Value) -> Result<Value, String> {
    let o = b.as_object().ok_or("a tunnel is a JSON object")?;
    if let Some(k) = o.keys().find(|k| !TUNNEL_FIELDS.contains(&k.as_str())) {
        return Err(format!(
            "unknown field: {}",
            k.chars().take(32).collect::<String>()
        ));
    }
    let mut out = o.clone();
    for end in ["entry", "exit"] {
        let sid = o.get(end).and_then(|v| v.as_str()).unwrap_or("");
        if !known_server(app, sid) {
            return Err(format!("{}: pick one of the panel's servers", end));
        }
        out.insert(end.into(), json!(agent_id(sid)));
    }
    Ok(Value::Object(out))
}

async fn after_change(app: &App) {
    if let Err(e) = super::refresh(app).await {
        eprintln!("tunnel controller: refresh after a change: {}", e);
    }
}

async fn add(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "nodes");
    let body = match to_controller(&app, &b) {
        Ok(v) => v,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    let c = match client_or_409(&app) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let r = c
        .call(reqwest::Method::POST, "/v1/tunnels", Some(&body))
        .await;
    after_change(&app).await;
    pass(r)
}

async fn edit(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    if !id_ok(&id) {
        return err(StatusCode::BAD_REQUEST, "bad tunnel id");
    }
    let body = match to_controller(&app, &b) {
        Ok(v) => v,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    let c = match client_or_409(&app) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let r = c
        .call(
            reqwest::Method::PUT,
            &format!("/v1/tunnels/{}", id),
            Some(&body),
        )
        .await;
    after_change(&app).await;
    pass(r)
}

async fn del(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    if !id_ok(&id) {
        return err(StatusCode::BAD_REQUEST, "bad tunnel id");
    }
    let c = match client_or_409(&app) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let r = c
        .call(
            reqwest::Method::DELETE,
            &format!("/v1/tunnels/{}", id),
            None,
        )
        .await;
    after_change(&app).await;
    pass(r)
}

/// The one line that installs the kanki-tunnel agent on a server and enrolls it
pub fn install_line(url: &str, pin: &str, join: &str) -> String {
    format!(
        "bash <(curl -fsSL https://raw.githubusercontent.com/{}/main/install.sh) agent --url {} --pin {} --join {}",
        crate::admin::tunnel_repo(),
        url,
        pin,
        join
    )
}

/// A join token for panel server `sid`: a new agent the first time, a fresh token for the same agent after
/// (reinstalling a server enrolls it again with the same id)
async fn join(State(app): St, h: HeaderMap, Path(sid): Path<String>) -> Response {
    guard!(app, h, "nodes");
    if !known_server(&app, &sid) {
        return err(StatusCode::NOT_FOUND, "unknown server");
    }
    let c = match client_or_409(&app) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let id = agent_id(&sid);
    let exists = snapshot().agents.iter().any(|a| a.id == id);
    let r = if exists {
        c.call(
            reqwest::Method::POST,
            &format!("/v1/agents/{}/join", id),
            Some(&json!({})),
        )
        .await
    } else {
        let name = crate::agents::server_names(&app)
            .get(&sid)
            .cloned()
            .unwrap_or_else(|| "Panel".to_string());
        let name: String = name.chars().take(64).collect();
        c.call(
            reqwest::Method::POST,
            "/v1/agents",
            Some(&json!({ "id": id, "name": name, "ref": sid })),
        )
        .await
    };
    after_change(&app).await;
    match r {
        Ok((st, v)) if (200..300).contains(&st) => {
            let cfg = client::settings(&app);
            let join = v["join"].as_str().unwrap_or("");
            let pin = client::clean_pin(&cfg.pin).unwrap_or_default();
            Json(json!({
                "join": join, "expires": v["expires"],
                "command": install_line(&cfg.url, &pin, join),
            }))
            .into_response()
        }
        other => pass(other),
    }
}

async fn agent_del(State(app): St, h: HeaderMap, Path(sid): Path<String>) -> Response {
    guard!(app, h, "nodes");
    if sid != "local" && !id_ok(&sid) {
        return err(StatusCode::BAD_REQUEST, "bad server id");
    }
    let c = match client_or_409(&app) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let r = c
        .call(
            reqwest::Method::DELETE,
            &format!("/v1/agents/{}", agent_id(&sid)),
            None,
        )
        .await;
    after_change(&app).await;
    pass(r)
}

async fn cfg_get(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    let c = client::settings(&app);
    let s = snapshot();
    Json(json!({
        "url": c.url, "pin": c.pin, "key_set": !c.key.is_empty(),
        "connected": s.at > 0 && s.error.is_empty(), "error": s.error, "at": s.at,
    }))
    .into_response()
}

/// Saves the controller's address, key and pin once a call with them works. An empty URL turns tunnels off.
async fn cfg_put(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "settings");
    let old = client::settings(&app);
    let s = |k: &str| b[k].as_str().unwrap_or("").trim().to_string();
    let url = s("url").trim_end_matches('/').to_string();
    let mut c = ApiCfg {
        url,
        // an empty key in the form keeps the stored one (the form never shows it)
        key: match s("key") {
            k if k.is_empty() => old.key.clone(),
            k => k,
        },
        pin: s("pin"),
    };
    if c.url.is_empty() {
        c = ApiCfg::default();
    } else {
        c.pin = match client::clean_pin(&c.pin) {
            Ok(p) => p,
            Err(e) => return err(StatusCode::BAD_REQUEST, &e),
        };
        if let Err(e) = c.check() {
            return err(StatusCode::BAD_REQUEST, &e);
        }
        let test = match Client::new(&c) {
            Ok(t) => t,
            Err(e) => return err(StatusCode::BAD_REQUEST, &e),
        };
        if let Err(e) = test.get::<Vec<Value>>("/v1/agents").await {
            return err(StatusCode::BAD_GATEWAY, &e);
        }
    }
    if let Err(e) = client::save(&app, &c) {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    after_change(&app).await;
    Json(json!({ "ok": true })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_fields_and_known_servers_reach_the_controller() {
        let app = crate::test_app();
        let ok = to_controller(
            &app,
            &json!({ "name": "a", "entry": "local", "exit": "local", "tcp": ["443"] }),
        )
        .unwrap();
        // the panel's own server is the controller's agent "panel"
        assert_eq!(ok["entry"], json!(super::super::PANEL_AGENT));
        // a field the panel does not pass on, a secret included, is refused
        for bad in [
            json!({ "name": "a", "entry": "local", "exit": "local", "token": "x" }),
            json!({ "name": "a", "entry": "local", "exit": "local", "id": "other" }),
            json!({ "name": "a", "entry": "nobody", "exit": "local" }),
            json!({ "name": "a", "entry": "local" }),
            json!(["not", "an", "object"]),
        ] {
            assert!(to_controller(&app, &bad).is_err(), "{}", bad);
        }
        assert!(id_ok("t1abc") && id_ok("x-1"));
        assert!(!id_ok("") && !id_ok("../v1") && !id_ok("A") && !id_ok(&"a".repeat(MAX_ID + 1)));
    }
}
