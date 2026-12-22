//! The values AmneziaWG shares between a server and its users (`awgconf`), changed from the panel on one server.
use crate::api::err;
use crate::awgconf::{self, Set};
use crate::guard;
use crate::App;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::sync::Arc;

type St = State<Arc<App>>;

pub fn router() -> Router<Arc<App>> {
    Router::new().route("/api/servers/:id/awg", post(change))
}

/// The set a request asks for: `gen` = a new one for apps of that AmneziaWG generation, `params` = these values
fn wanted(b: &Value) -> Result<Set, String> {
    if !b["gen"].is_null() {
        return match b["gen"].as_u64() {
            Some(g @ 1..=3) => Ok(awgconf::fresh(g as u8)),
            _ => Err("gen: 1, 2 or 3".into()),
        };
    }
    let mut s: Set = serde_json::from_value(b["params"].clone())
        .map_err(|_| "params: an object of AmneziaWG values".to_string())?;
    s.retain(|_, v| {
        *v = v.trim().to_string();
        !v.is_empty()
    });
    awgconf::check_set(&s)?;
    if ["S1", "S2", "H1"].iter().any(|k| !s.contains_key(*k)) {
        return Err("S1, S2 and H1 to H4 are needed: without them it is plain WireGuard".into());
    }
    Ok(s)
}

/// New shared values for a server's AmneziaWG. The server tries them out before it takes them. Every AmneziaWG config
/// made for it until now stops working: the page says so before it asks.
async fn change(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    let nid = match crate::servers::node_of_key(&app, &id) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let Some(n) = app.db.node(&nid) else {
        return err(StatusCode::NOT_FOUND, "unknown server");
    };
    let set = match wanted(&b) {
        Ok(s) => s,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    let level = crate::api::node_info(&n)["awg_level"].as_u64().unwrap_or(0);
    let need = u64::from(awgconf::generation(&set));
    if level == 0 {
        return err(
            StatusCode::CONFLICT,
            "AmneziaWG does not run on this server, or its agent is from before 4.3: update it first",
        );
    }
    if need > level {
        return err(
            StatusCode::CONFLICT,
            &format!("this server's AmneziaWG knows generation {} at most, these values need {}: update its packages first", level, need),
        );
    }
    let body = json!({ "params": set });
    let done = if nid == "local" {
        crate::apply::set_awg(&app, &body).await
    } else {
        match crate::nodecall::remote_post_json(&app, &n, "/agent/awg", &body).await {
            Some(v) if v["ok"].as_bool() == Some(true) => Ok(()),
            Some(v) => Err(v["error"].as_str().unwrap_or("it refused").to_string()),
            None => Err("the server did not answer".to_string()),
        }
    };
    if let Err(e) = done {
        return err(StatusCode::BAD_GATEWAY, &e);
    }
    // the configs are made from what the server says: read again now, not at the next round
    let info = if nid == "local" {
        Some(crate::apply::local_info_async(&app).await)
    } else {
        crate::nodecall::remote_info(&app, &n.address, &n.token, n.insecure).await
    };
    if let Some(info) = info {
        if let Err(e) = app.db.exec(
            "UPDATE nodes SET info=?1 WHERE id=?2",
            &[&info.to_string(), &n.id],
        ) {
            eprintln!("servers: the info of {} was not saved: {}", n.name, e);
        }
    }
    crate::events::acted(&app, &id, "cores");
    crate::api::spawn_sync(&app);
    Json(json!({ "ok": true, "params": set })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_a_whole_set_or_a_new_one() {
        for g in 1..=3u8 {
            assert_eq!(
                awgconf::generation(&wanted(&json!({ "gen": g })).unwrap()),
                g
            );
        }
        let good = json!({ "params": { "Jc": " 4 ", "S1": "15", "S2": "80", "S3": "", "H1": "5", "H2": "6", "H3": "7", "H4": "8" } });
        let s = wanted(&good).unwrap();
        assert_eq!((s["Jc"].as_str(), s.contains_key("S3")), ("4", false));
        for bad in [
            json!({}),
            json!({ "gen": 4 }),
            json!({ "gen": "x" }),
            json!({ "params": [1] }),
            json!({ "params": { "Jc": "4" } }),
            json!({ "params": { "S1": "15", "S2": "71", "H1": "5", "H2": "6", "H3": "7", "H4": "8" } }),
            json!({ "params": { "PostUp": "x", "S1": "15", "S2": "80", "H1": "5", "H2": "6", "H3": "7", "H4": "8" } }),
        ] {
            assert!(wanted(&bad).is_err(), "{}", bad);
        }
    }
}
