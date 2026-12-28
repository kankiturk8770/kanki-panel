//! Admin extras: system stats, services, bot management, bulk actions, self-update, repair
use crate::api::{err, user_json};
use crate::guard;
use crate::App;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;

mod bots;
mod leftover;
mod logs;
mod services;
mod system;
#[cfg(test)]
mod tests;
mod update;

pub use bots::*;
pub use logs::*;
pub use services::*;
pub use system::*;
pub use update::*;

type St = State<Arc<App>>;

/// What `cmd args...` printed (empty when it could not run; `systemctl is-active` exits non-zero for
/// "inactive", which is still the answer)
fn sh(cmd: &str, args: &[&str]) -> String {
    let (_, out) = crate::sys::run(cmd, args, 20);
    out.trim().to_string()
}

fn read(p: &str) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

// ------------------------------------------------------------ change the VPN ports of this server

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/api/system", get(system))
        .route("/api/live", get(live))
        .route("/api/logs", get(logs))
        .route("/api/logs/clear", post(clear_logs))
        .route("/api/services/:name/:action", post(service_action))
        .route("/api/bot", get(bot_get).put(bot_put).delete(bot_delete))
        .route("/api/bot/test", post(bot_test))
        .route("/api/bot/pause", post(bot_pause))
        .route("/api/bulk/users", post(bulk))
        .route("/api/update/check", get(update_check))
        .route("/api/qr", get(qr))
}

/// The longest text the admin QR endpoint takes
const QR_MAX: usize = 2048;

async fn qr(State(app): St, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    guard!(app, h, "users:read");
    let text = q.get("text").cloned().unwrap_or_default();
    // 3.68: a QR code holds at most ~2.9 KB; longer input is refused before any work
    if text.is_empty() || text.len() > QR_MAX {
        return err(StatusCode::BAD_REQUEST, "text: 1 to 2048 bytes");
    }
    match crate::util::qr_svg(&text) {
        Some(svg) => ([(axum::http::header::CONTENT_TYPE, "image/svg+xml")], svg).into_response(),
        None => err(StatusCode::BAD_REQUEST, "too large"),
    }
}

// ---------------------------------------------------------------- bulk
/// The most users one bulk request may change
const BULK_MAX: usize = 1000;

async fn bulk(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "users:write");
    let Some(raw) = b["ids"].as_array() else {
        return err(StatusCode::BAD_REQUEST, "ids: a list of user ids");
    };
    // 3.68: one request changes at most this many users (each change is a database write and a sync)
    if raw.len() > BULK_MAX {
        return err(
            StatusCode::BAD_REQUEST,
            &format!("at most {} users at once", BULK_MAX),
        );
    }
    // 3.85: every id is a user id (none silently left out), each once; the action is known before any user changes
    let mut ids: Vec<i64> = Vec::with_capacity(raw.len());
    for x in raw {
        match x.as_i64() {
            Some(i) if i > 0 => {
                if !ids.contains(&i) {
                    ids.push(i);
                }
            }
            _ => return err(StatusCode::BAD_REQUEST, "ids: a list of user ids"),
        }
    }
    if ids.is_empty() {
        return err(StatusCode::BAD_REQUEST, "no users chosen");
    }
    let action = b["action"].as_str().unwrap_or("").to_string();
    if let Err(e) = crate::api::check_user_action(&action, &b) {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    let mut failed: Vec<Value> = vec![];
    for id in &ids {
        if let Err(e) = crate::api::user_action(&app, *id, &action, &b) {
            failed.push(json!({ "id": id, "error": e }));
        }
    }
    if failed.len() < ids.len() {
        crate::api::spawn_sync(&app);
    }
    let users: Vec<Value> = ids
        .iter()
        .filter_map(|i| app.db.user(*i))
        .map(|u| user_json(&app, &u))
        .collect();
    Json(json!({"ok": failed.is_empty(), "count": ids.len() - failed.len(), "failed": failed, "users": users})).into_response()
}
