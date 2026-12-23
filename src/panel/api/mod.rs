//! Web: management API, subscription page, client configs, node agent, Hysteria2 auth
use crate::apply::SyncReq;
use crate::db::{Node, User};
use crate::guard;
use crate::sync;
use crate::util::{self, esc, iso, now, pct, rand_token, valid_cfg_name};
use crate::App;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

mod agent;
mod config;
mod entry;
mod join;
mod names;
mod nodes;
mod page;
mod settings;
mod sub;
mod subpage;
#[cfg(test)]
mod tests;
mod users;
mod v2;

pub use agent::*;
pub use config::*;
pub use entry::*;
use join::*;
pub use names::*;
pub use nodes::*;
pub use page::*;
pub(crate) use settings::*;
pub(crate) use sub::*;
pub(crate) use subpage::*;
pub use users::*;
pub(crate) use v2::*;

type St = State<Arc<App>>;

pub fn err(code: StatusCode, msg: &str) -> Response {
    (code, Json(json!({ "error": msg }))).into_response()
}

pub(crate) fn spawn_sync(app: &Arc<App>) {
    // many changes in a row (bulk edits, a script on the API) need one more round, not one each: a round
    // already waiting reads the database when it starts, so it carries every change made before that
    static WAITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if WAITING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let a = app.clone();
    tokio::spawn(async move {
        // wait for a running round to end, then take the changes from here on
        drop(a.sync_lock.lock().await);
        WAITING.store(false, std::sync::atomic::Ordering::SeqCst);
        sync::sync_all(&a).await
    });
}

/// Public panel origin used in subscription links
pub fn origin(app: &App) -> String {
    // a separate subscription domain set up by the panel itself (Caddy + its own SSL) wins
    let sd = app.db.get("sub_domain");
    if !sd.trim().is_empty() {
        return format!("https://{}", sd.trim());
    }
    let base = app.db.get("sub_base");
    if !base.trim().is_empty() {
        return base.trim().trim_end_matches('/').to_string();
    }
    let domain = app.env.get("DOMAIN").cloned().unwrap_or_default();
    match app
        .env
        .get("HTTPS_PORT")
        .map(|s| s.trim())
        .filter(|p| !p.is_empty() && *p != "443")
    {
        Some(p) => format!("https://{}:{}", domain, p),
        None => format!("https://{}", domain),
    }
}

/// Base of the subscription links: the Iran server when it serves them, otherwise `origin`
pub fn sub_origin(app: &App) -> String {
    crate::subiran::origin(app).unwrap_or_else(|| origin(app))
}

/// Public host users connect to on the main server (settings > env ENDPOINT > env DOMAIN)
pub fn panel_endpoint(app: &App) -> String {
    let s = app.db.get("endpoint");
    if !s.trim().is_empty() {
        return s.trim().to_string();
    }
    app.env
        .get("ENDPOINT")
        .cloned()
        .filter(|s| !s.is_empty())
        .or_else(|| app.env.get("DOMAIN").cloned())
        .unwrap_or_default()
}

pub fn endpoint(app: &App, n: &Node) -> String {
    if n.endpoint_mode == "panel" || n.endpoint.trim().is_empty() {
        panel_endpoint(app)
    } else {
        n.endpoint.trim().to_string()
    }
}

// ============================================================ routes

pub fn master_router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(|| async { Redirect::to("/admin") }))
        .route(
            "/admin",
            get(|h: HeaderMap| async move {
                static GZ: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
                let gz = GZ.get_or_init(|| gzip(admin_page().as_bytes()));
                maybe_gzip(
                    &h,
                    admin_page().as_bytes(),
                    gz,
                    "text/html; charset=utf-8",
                    "no-store",
                    true,
                )
            }),
        )
        // Vazirmatn (SIL Open Font License), shared by the panel and the subscription page
        .route(
            "/assets/vazirmatn.woff",
            get(|| async {
                (
                    [
                        (header::CONTENT_TYPE, "font/woff"),
                        (header::CACHE_CONTROL, "public, max-age=2592000, immutable"),
                    ],
                    &include_bytes!("../../../assets/fonts/vazirmatn.woff")[..],
                )
            }),
        )
        // the K shield of the mini app and the subscription page (256 px WebP)
        .route(
            "/assets/kanki-logo.webp",
            get(|| async {
                (
                    [
                        (header::CONTENT_TYPE, "image/webp"),
                        (header::CACHE_CONTROL, "public, max-age=604800, immutable"),
                    ],
                    &include_bytes!("../../../assets/sub/kanki-logo.webp")[..],
                )
            }),
        )
        // the look of the panel, out of the page so a phone keeps it until the next update (?v=<version>)
        .route(
            "/assets/kanki-panel.css",
            get(|h: HeaderMap| async move {
                static GZ: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
                let css = include_str!("../../../assets/panel/panel.css").as_bytes();
                maybe_gzip(
                    &h,
                    css,
                    GZ.get_or_init(|| gzip(css)),
                    "text/css; charset=utf-8",
                    "public, max-age=31536000, immutable",
                    false,
                )
            }),
        )
        // the page asks for it with ?v=<version>, so a phone keeps it until the next update
        .route(
            "/assets/kanki-panel.js",
            get(|h: HeaderMap| async move {
                static GZ: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
                let js = PANEL_JS.as_bytes();
                maybe_gzip(
                    &h,
                    js,
                    GZ.get_or_init(|| gzip(js)),
                    "application/javascript; charset=utf-8",
                    "public, max-age=31536000, immutable",
                    false,
                )
            }),
        )
        .route("/api/overview", get(overview))
        .route("/api/users", get(users_list).post(users_create))
        .route(
            "/api/users/:id",
            axum::routing::put(users_update).delete(users_delete),
        )
        .route("/api/users/:id/:action", post(users_action))
        .route("/api/users/:id/amnezia/:platform", get(users_amnezia))
        .route("/api/trials", get(trials_list))
        .route("/api/trials/:id", axum::routing::delete(trials_delete))
        .route("/api/nodes", get(nodes_list).post(nodes_add))
        .route("/api/mtu", get(mtu_report))
        .route(
            "/api/nodes/:id",
            axum::routing::put(nodes_edit).delete(nodes_delete),
        )
        .route("/api/nodes/:id/:action", post(nodes_action))
        .route("/api/protocols/:proto/:action", post(proto_all))
        .route("/join/register", post(node_join_register))
        .route("/api/settings", get(settings_get).put(settings_put))
        .route("/api/settings/apply-endpoint", post(apply_endpoint_all))
        .route("/sub/:code", get(sub_page))
        .route("/sub/:code/raw", get(sub_raw))
        .route("/sub/:code/json", get(sub_json))
        .route("/sub/:code/xray", get(sub_xray))
        .route("/sub/:code/xjson", get(sub_xray_json))
        .route("/sub/:code/v2", get(sub_v2))
        .route("/sub/:code/xqr/:i", get(sub_xray_qr))
        .route("/sub/:code/xl/:i", get(sub_xray_link))
        .route("/sub/:code/v2qr", get(sub_v2_qr))
        .route("/sub/:code/v2l/:i", get(sub_v2_one))
        .route("/sub/:code/v2l/:i/qr", get(sub_v2_one_qr))
        .route("/sub/:code/v2all", get(sub_v2_all))
        .route("/sub/:code/qr", get(sub_link_qr))
        .route("/sub/:code/amnezia/:platform", get(sub_amnezia))
        // the same without the code in the URL (3.65, `sublink`): a hashed link, or the code in a header
        .route("/sub/h/:hash", get(sub_hashed))
        .route("/sub/h/:hash/:kind", get(sub_hashed_kind))
        .route("/sub/me", get(sub_header))
        .route("/sub/me/:kind", get(sub_header_kind))
        .route("/api/config/:id/:proto", get(config_file))
        .route("/api/config/:id/:proto/:extra", get(config_file_extra))
        .route("/hy2/auth", post(hy2_auth))
        .merge(crate::auth::router())
        .merge(crate::miniapp::router())
        .merge(crate::admin::router())
        .merge(crate::backup::router())
        .merge(crate::apps::router())
        .merge(crate::clientdl::router())
        .merge(crate::subdomain::router())
        .merge(crate::cdn::router())
        .merge(crate::subiran::router())
        .merge(crate::migrate::router())
        .merge(crate::srvtraffic::router())
        .merge(crate::events::router())
        .merge(crate::servers::router())
        .merge(crate::awgset::router())
        .merge(crate::ports::router())
        .merge(crate::domain::router())
        .merge(crate::agents::router())
        .merge(crate::tunnelapi::routes::router())
        .merge(crate::xray::panel::router())
        .layer(axum::middleware::from_fn_with_state(
            app.clone(),
            crate::auth::middleware,
        ))
        .layer(axum::middleware::from_fn(security_headers))
        // 2 MiB for every route: login, join and hy2/auth are open to strangers and must not make the
        // server buffer more. Only the backup upload gets a bigger limit (see backup::router).
        .layer(axum::extract::DefaultBodyLimit::max(2 * 1024 * 1024))
        .with_state(app)
}

// ============================================================ overview

// ============================================================ users

// ============================================================ nodes

// ============================================================ node join (one-time token)

// ============================================================ settings / plans

// ============================================================ subscription page (Kanki app)

// ============================================================ Hysteria2 auth (local only, blocked at Caddy)

// ============================================================ node agent
