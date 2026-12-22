//! The bot's mini app (Telegram Web App): a customer opens it from the bot and sees every account they
//! bought (data, days, subscription link, servers), and from there gets the AmneziaVPN backup or the configs.
//!
//! Who is asking comes only from Telegram's signed init data (`Telegram.WebApp.initData`), checked with
//! the bot token (core.telegram.org/bots/webapps, "Validating data received via the Mini App"); a customer
//! sees only the accounts with their own Telegram id.
//!
//! 3.70 hardening: the init data comes ONLY in the `X-Tg-Init` header (never in a URL, where proxies and logs keep
//! it) and is good for `INIT_MAX_AGE`; every call that changes something (`/tg/api/buy`, `/trial`, `/send`,
//! `/upgrade`, `/file`, the admin writes) is a POST with a one-time `X-Tg-Nonce` kept in SQLite (a replayed request
//! is refused); customer routes take only init data signed by the SALES bot (the report bot's never names a
//! customer); the admin routes check the numeric Telegram id against the admin list of the bot that signed it.
//! The AmneziaVPN backup is downloaded with a one-time ticket (`/tg/api/file` POST → `?t=`): Telegram's
//! downloadFile cannot send headers, and the ticket names one account of the caller, for 2 minutes, once.

use crate::db::User;
use crate::util::{now, pct_decode};
use crate::App;
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::HashMap;
use std::sync::Arc;

type St = State<Arc<App>>;

/// How long a signed init data stays good (Telegram signs it when the mini app opens; 3.70: 1 hour, was 24)
const INIT_MAX_AGE: i64 = 3600;
/// How long a download ticket stays good
const TICKET_TTL: i64 = 120;

/// The address of the mini app: always on the panel's own address (its domain or subscription domain), never
/// on the Iran subscription relay. Telegram itself is filtered in Iran, so whoever opens the bot already gets
/// past the filter, and the relay's domain on the Iran server did not open in Telegram.
pub fn url(app: &App) -> String {
    format!("{}/tg/", crate::api::origin(app))
}

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/tg/", get(page))
        .route("/tg/api/me", get(me))
        .route("/tg/api/send", post(send))
        .route("/tg/api/file", get(file).post(file_ticket))
        .route("/tg/api/shop", get(shop))
        .route("/tg/api/buy", post(buy))
        .route("/tg/api/trial", post(trial))
        .route("/tg/api/upgrade", post(upgrade))
        .route("/tg/api/admin/whoami", get(admin_whoami))
        // the bot's admins: button texts, premium emoji and colours (3.34, bot/buttons.rs)
        .route(
            "/tg/api/admin/buttons",
            get(admin_buttons).post(admin_buttons_save),
        )
        .route("/tg/api/admin/ask", post(admin_ask))
        .route("/tg/api/admin/preview", post(admin_preview))
        .route("/tg/api/admin/emoji/:id", get(admin_emoji))
        // the bot's admins: path quality of every tunnel, and the path alerts switch (3.36)
        .route(
            "/tg/api/admin/paths",
            get(admin_paths).post(admin_paths_set),
        )
        // 3.48: the bot's whole management (sales settings, plans, discount codes, the smart channel, the app
        // message) lives in the admin mini app, not in the web panel: the same routes, reached from here
        .route("/tg/api/admin/panel", axum::routing::post(admin_panel))
        // 3.48.1: the report bot's mini app: the whole state of the panel, its servers and its tunnels (read only)
        .route("/tg/api/admin/monitor", get(admin_monitor))
        // 3.56: gifts of days and volume from the admin mini app: to every active account, to the buyers or to
        // the accounts the admin picks, with a log of what was given
        .route("/tg/api/admin/gift", get(admin_gift_list).post(admin_gift))
}

/// A GET of one of the panel's own routes, from inside, with the read key (`auth::internal_read_token`)
async fn read_inside(app: &Arc<App>, path: &str) -> Value {
    use tower::ServiceExt;
    let Ok(req) = axum::http::Request::builder()
        .method("GET")
        .uri(path)
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", crate::auth::internal_read_token()),
        )
        .body(axum::body::Body::empty())
    else {
        return Value::Null;
    };
    let Ok(res) = crate::api::master_router(app.clone()).oneshot(req).await;
    let bytes = axum::body::to_bytes(res.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap_or_default();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

/// Only the named fields of a JSON object
fn pick(v: &Value, keys: &[&str]) -> Value {
    let mut o = serde_json::Map::new();
    for k in keys {
        if let Some(x) = v.get(*k) {
            o.insert(k.to_string(), x.clone());
        }
    }
    Value::Object(o)
}

/// The report bot's page: the panel server, both bots, every server (health, resources, cores) and every tunnel
/// (state, both ends, ping, loss, transport), the last errors, and the paths. Only for the report bot's admins (4.0: the
/// sales bot has no page about servers or tunnels); no token, key or password of anything is in it.
async fn admin_monitor(State(app): St, h: HeaderMap) -> Response {
    if let Err(r) = report_admin(&app, &h) {
        return r;
    }
    let (sys, nodes, tun, logs, ov) = tokio::join!(
        read_inside(&app, "/api/system"),
        read_inside(&app, "/api/nodes"),
        read_inside(&app, "/api/tunnels"),
        read_inside(&app, "/api/logs?src=all&n=400"),
        read_inside(&app, "/api/overview")
    );
    let nodes: Vec<Value> = nodes
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|n| {
            let mut x = pick(
                n,
                &[
                    "id",
                    "name",
                    "enabled",
                    "online",
                    "last_sync",
                    "maint",
                    "drain",
                    "sync_state",
                    "users",
                    "cc",
                ],
            );
            // the address people connect to (never the API address with its port)
            x["host"] = n["effective_endpoint"].clone();
            x["info"] = pick(&n["info"], &["version", "stats", "services", "cores"]);
            x
        })
        .collect();
    let servers: Vec<Value> = tun["servers"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|s| {
            pick(
                s,
                &[
                    "id",
                    "name",
                    "local",
                    "online",
                    "last_seen",
                    "version",
                    "loc",
                    "cc",
                ],
            )
        })
        .collect();
    let st = |v: &Value| {
        pick(
            v,
            &[
                "links",
                "want",
                "rtt_ms",
                "rx_bytes",
                "tx_bytes",
                "streams",
                "udp_flows",
                "error",
                "since",
                "transport",
                "listening",
                "quality",
                "lanes",
            ],
        )
    };
    let tunnels: Vec<Value> = tun["tunnels"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|t| {
            let mut x = pick(
                t,
                &[
                    "id",
                    "name",
                    "entry",
                    "exit",
                    "mode",
                    "transport",
                    "kind",
                    "port",
                    "enabled",
                    "state",
                    "fec",
                    "dup",
                    "auto",
                    "switched",
                    "switch_note",
                    "route",
                    "hop",
                ],
            );
            x["entry_status"] = st(&t["entry_status"]);
            x["exit_status"] = st(&t["exit_status"]);
            x
        })
        .collect();
    // the errors of the last log lines, newest first
    let errs: Vec<Value> = logs["lines"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .rev()
        .filter(|l| {
            let m = l["m"].as_str().unwrap_or("").to_lowercase();
            l["p"].as_i64().map(|p| p <= 3).unwrap_or(false)
                || [
                    "error", "fatal", "panic", "failed", "failure", "critical", "refused",
                ]
                .iter()
                .any(|w| m.contains(w))
        })
        .take(20)
        .map(|l| pick(&l, &["ts", "u", "m"]))
        .collect();
    let bot = crate::bot::running().map(|_| ()).is_some();
    let alive = |k: &str| now() - app.db.get(k).parse::<i64>().unwrap_or(0) < 120;
    ([(header::CACHE_CONTROL, "no-store")], Json(json!({
        "now": now(),
        "panel": pick(&sys, &["host", "kernel", "version", "uptime", "cpu", "load", "cores", "mem_total", "mem_used", "disk_total", "disk_used", "swap_total", "swap_used", "services", "iface"]),
        "users": pick(&ov, &["users", "active", "online", "expired", "disabled", "traffic_gb", "pending_orders"]),
        "bots": {
            "sales": { "set": !crate::bot::bot_token(&app).is_empty(), "running": bot, "online": now() - app.bot_alive.load(std::sync::atomic::Ordering::Relaxed) < 120,
                "paused": app.db.on("bot_paused"), "error": app.db.get("bot_poll_error"), "username": app.db.get("bot_username") },
            "report": { "set": !crate::monitor::mon_token(&app).is_empty(), "online": alive("mon_alive"), "error": app.db.get("mon_error"), "username": app.db.get("mon_username") },
        },
        "alerts_on": app.db.get("tg_alerts") != "0",
        "nodes": nodes, "servers": servers, "tunnels": tunnels, "errors": errs,
        "paths": crate::tunnelapi::view(&app),
    }))).into_response()
}

/// The settings the bot's admins change from the mini app (the web panel keeps only the bot's token)
pub const BOT_KEYS: &[&str] = &[
    "sales_on",
    "warn_on",
    "mini_menu",
    "brand_name",
    "support",
    "app_link",
    "win_link",
    "channel",
    "welcome",
    "trial_on",
    "trial_mb",
    "trial_hours",
    "app_trial_mb",
    "app_trial_hours",
    "app_offer_pct",
    "app_offer_hours",
    "ref_gb",
    "ref_days",
    "ref_pct",
    "ref_new_pct",
    "trial_offer_pct",
    "trial_offer_hours",
    "back_pct",
    "back_hours",
    "renew_bonus_pct",
    "card_on",
    "card_number",
    "card_holder",
    "wallet_on",
    "wallet_text",
    "ton_address",
    "usdt_address",
    "usd_rate",
    "np_on",
    "np_key",
    "np_coins",
    "zp_on",
    "zp_merchant",
    "zp_callback",
    "ton_on",
    "stars_on",
    "star_usd",
    "toncenter_key",
    "cp_on",
    "cp_min_gb",
    "cp_max_gb",
    "cp_days",
    "cp_users",
    "price_rules",
    "pricing",
    "upgrade_credit_pct",
    "game_protocols",
    "v2ray_protocols",
];

/// The panel routes the admin mini app may use: (method, path start, exact or the start of a longer path)
fn bridge_ok(method: &str, path: &str) -> bool {
    // the path is used as it is: no query or fragment (the filters below compare the whole path), no tricks.
    // 3.70: only plain path characters (no %-escapes, so no encoded `..`, `/` or `\\` either), at most 128 bytes,
    // and an id after a known prefix is one plain segment
    if path.len() > 128
        || !path.starts_with("/api/")
        || !path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/_-.".contains(&c))
        || path.contains("..")
        || path.contains("//")
        || path.ends_with('/')
    {
        return false;
    }
    let p = path;
    let exact = |x: &str| p == x;
    let under =
        |x: &str| p.starts_with(x) && p.len() > x.len() && !p[x.len()..].contains(['/', '.']);
    match method {
        "GET" => {
            exact("/api/settings")
                || exact("/api/plans")
                || exact("/api/discounts")
                || exact("/api/campaigns")
                || exact("/api/channel")
                || exact("/api/app-msg")
                || exact("/api/overview")
                || exact("/api/bot")
        }
        "PUT" => {
            exact("/api/settings")
                || exact("/api/plans/category")
                || under("/api/plans/")
                || under("/api/campaigns/")
                || exact("/api/channel")
                || exact("/api/app-msg")
        }
        "POST" => {
            exact("/api/plans")
                || exact("/api/plans/bulk")
                || exact("/api/plans/standard")
                || exact("/api/discounts")
                || exact("/api/campaigns")
                || exact("/api/channel/preview")
                || exact("/api/channel/post")
                || exact("/api/channel/ai-test")
                || exact("/api/channel/campaign")
        }
        "DELETE" => {
            under("/api/plans/")
                || under("/api/discounts/")
                || under("/api/campaigns/")
                || exact("/api/app-msg")
        }
        _ => false,
    }
}

/// One call of the admin mini app into the panel's own routes: only the sales bot's admins, only the routes above,
/// and only the bot's settings
async fn admin_panel(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    let tg = match sales_admin(&app, &h) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let method = b["method"].as_str().unwrap_or("GET").to_ascii_uppercase();
    // a change through the bridge is a one-time request like every other change of the mini app
    if method != "GET" {
        if let Err(r) = fresh_nonce(&app, &h, tg) {
            return r;
        }
    }
    let path = b["path"].as_str().unwrap_or("").to_string();
    if !bridge_ok(&method, &path) {
        return fail(StatusCode::FORBIDDEN, "not allowed here");
    }
    let mut body = b.get("body").cloned().unwrap_or(Value::Null);
    let settings = path == "/api/settings";
    if settings && method == "PUT" {
        // only the bot's own settings (the panel's are the panel's)
        let mut o = serde_json::Map::new();
        for (k, v) in body.as_object().cloned().unwrap_or_default() {
            if BOT_KEYS.contains(&k.as_str()) {
                o.insert(k, v);
            }
        }
        body = Value::Object(o);
    }
    use tower::ServiceExt;
    let req = axum::http::Request::builder()
        .method(method.as_str())
        .uri(&path)
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", crate::auth::internal_token()),
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(if body.is_null() {
            String::new()
        } else {
            body.to_string()
        }));
    let Ok(req) = req else {
        return fail(StatusCode::BAD_REQUEST, "bad request");
    };
    let Ok(res) = crate::api::master_router(app.clone()).oneshot(req).await;
    if settings && method == "GET" {
        // the bot's settings only
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 4 * 1024 * 1024)
            .await
            .unwrap_or_default();
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let mut o = serde_json::Map::new();
        for k in BOT_KEYS {
            if let Some(x) = v.get(*k) {
                o.insert(k.to_string(), x.clone());
            }
        }
        return (
            status,
            [(header::CACHE_CONTROL, "no-store")],
            Json(Value::Object(o)),
        )
            .into_response();
    }
    if path == "/api/bot" {
        // the bot's state, never its token
        let bytes = axum::body::to_bytes(res.into_body(), 1024 * 1024)
            .await
            .unwrap_or_default();
        let mut v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if let Some(o) = v.as_object_mut() {
            o.retain(|k, _| {
                ["online", "paused", "username", "name", "conflict", "error"].contains(&k.as_str())
            });
        }
        return Json(v).into_response();
    }
    res
}

/// The sales bot's own admins (the report bot's admins only read)
fn sales_admin(app: &App, h: &HeaderMap) -> Result<i64, Response> {
    match signed_by(app, h)? {
        (tg, Signer::Sales) if is_sales_admin(app, tg) => Ok(tg),
        _ => Err(fail(StatusCode::FORBIDDEN, "admins only")),
    }
}

/// The sales bot's admin list (numeric Telegram ids only; anything else in it names nobody)
fn is_sales_admin(app: &App, tg: i64) -> bool {
    tg > 0
        && crate::bot::bot_admins_raw(app)
            .split(',')
            .filter_map(|x| x.trim().parse::<i64>().ok())
            .any(|a| a == tg)
}

/// The gift page: every customer account (not trials) with what a gift can add to it, newest buyers first,
/// and the last gifts given
async fn admin_gift_list(State(app): St, h: HeaderMap) -> Response {
    if let Err(r) = sales_admin(&app, &h) {
        return r;
    }
    let names: HashMap<i64, String> = app.db.with(|c| {
        let Ok(mut st) = c.prepare("SELECT tg_id, COALESCE(name,'') FROM bot_users") else {
            return HashMap::new();
        };
        st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map(|it| it.filter_map(|x| x.ok()).collect())
            .unwrap_or_default()
    });
    // the last paid order of each Telegram user: a buyer
    let bought: HashMap<i64, i64> = app.db.with(|c| {
        let Ok(mut st) =
            c.prepare("SELECT tg_id, MAX(created) FROM orders WHERE status='done' GROUP BY tg_id")
        else {
            return HashMap::new();
        };
        st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .map(|it| it.filter_map(|x| x.ok()).collect())
            .unwrap_or_default()
    });
    let mut list: Vec<Value> = app.db.users().into_iter().filter(|u| u.notes != "trial").map(|u| json!({
        "id": u.id, "name": u.username, "tg": u.tg_id, "tg_name": names.get(&u.tg_id).cloned().unwrap_or_default(),
        "active": u.active(), "enabled": u.enabled, "expired": u.expired(), "expires_at": u.expires_at, "limit_gb": u.limit_gb,
        "left_gb": if u.limit_gb > 0.0 { ((u.limit_gb - u.used_gb()).max(0.0) * 10.0).round() / 10.0 } else { 0.0 },
        "bought": bought.get(&u.tg_id).copied().unwrap_or(0),
    })).collect();
    list.sort_by_key(|x| {
        std::cmp::Reverse((
            x["bought"].as_i64().unwrap_or(0),
            x["id"].as_i64().unwrap_or(0),
        ))
    });
    let log: Value = serde_json::from_str(&app.db.get("gift_log")).unwrap_or(json!([]));
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "accounts": list, "log": log })),
    )
        .into_response()
}

/// Gives days and volume: `{to: "active" | "buyers" | "ids", ids: [...], days, gb, why, nonce}`. "active" is every
/// working account a gift can grow (as the bot's «gift for everyone»), "buyers" the same but only for those who
/// paid at least once, "ids" exactly the picked accounts (an expired one comes back, as for one person in the bot).
async fn admin_gift(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    let tg = match sales_admin(&app, &h) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let Some(bot) = crate::bot::running() else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "the bot is off");
    };
    let num = |k: &str| {
        b[k].as_f64()
            .or_else(|| b[k].as_str().and_then(|s| s.trim().parse().ok()))
            .unwrap_or(0.0)
    };
    let why: String = b["why"]
        .as_str()
        .unwrap_or("")
        .trim()
        .chars()
        .take(200)
        .collect();
    let (days, gb, why) =
        match crate::bot::parse_gift(&format!("{} {} {}", num("days") as i64, num("gb"), why)) {
            Ok(x) => x,
            Err(e) => {
                return fail(
                    StatusCode::BAD_REQUEST,
                    &e.replace("<code>", "")
                        .replace("</code>", "")
                        .replace("⚠️ ", ""),
                )
            }
        };
    let nonce: String = b["nonce"]
        .as_str()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(40)
        .collect();
    if nonce.len() < 8 {
        return fail(StatusCode::BAD_REQUEST, "nonce");
    }
    let to = b["to"].as_str().unwrap_or("");
    let users: Vec<crate::db::User> = match to {
        "active" => bot.gift_targets(days, gb),
        "buyers" => {
            let paid: std::collections::HashSet<i64> = app.db.with(|c| {
                let Ok(mut st) = c.prepare("SELECT DISTINCT tg_id FROM orders WHERE status='done'")
                else {
                    return Default::default();
                };
                st.query_map([], |r| r.get::<_, i64>(0))
                    .map(|it| it.filter_map(|x| x.ok()).collect())
                    .unwrap_or_default()
            });
            bot.gift_targets(days, gb)
                .into_iter()
                .filter(|u| u.tg_id != 0 && paid.contains(&u.tg_id))
                .collect()
        }
        "ids" => {
            let ids: Vec<i64> = b["ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_i64())
                .take(2000)
                .collect();
            ids.iter()
                .filter_map(|id| app.db.user(*id))
                .filter(|u| u.notes != "trial")
                .collect()
        }
        _ => return fail(StatusCode::BAD_REQUEST, "to: active, buyers or ids"),
    };
    if users.is_empty() {
        return fail(StatusCode::BAD_REQUEST, "no account gets this gift");
    }
    // 3.70: the gift's one-time key is kept in SQLite for good (a restart no longer forgets it); 3.85: spent only once
    // the gift is known to be valid (a wrong one can be fixed and sent again with the same key)
    match app.db.with(|c| {
        c.execute(
            "INSERT OR IGNORE INTO gift_nonces(nonce, at) VALUES(?1, ?2)",
            rusqlite::params![nonce, now()],
        )
    }) {
        Ok(1) => {}
        Ok(_) => return fail(StatusCode::CONFLICT, "this gift was already given"),
        Err(_) => {
            return fail(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the gift could not be recorded",
            )
        }
    }
    let (n, told) = bot.give_gift(&users, days, gb, &why).await;
    {
        // two gifts at once both stay in the log
        static LOG: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = LOG.lock().unwrap_or_else(|e| e.into_inner());
        let mut log: Vec<Value> = serde_json::from_str(&app.db.get("gift_log")).unwrap_or_default();
        log.insert(0, json!({ "at": crate::util::now(), "by": tg, "to": to, "count": n, "told": told, "days": days, "gb": gb, "why": why }));
        log.truncate(30);
        app.db.set("gift_log", &Value::Array(log).to_string());
    }
    Json(json!({ "ok": true, "count": n, "told": told })).into_response()
}

/// The customer of a request, only when they are one of the bot's admins
/// (3.70: an admin of the bot that SIGNED the init data: a sales-bot page for the sales bot's admins, a report-bot
/// page for the report bot's; never one bot's page with the other's list)
fn admin_of(app: &App, h: &HeaderMap) -> Result<i64, Response> {
    let (tg, by) = signed_by(app, h)?;
    let is = match by {
        Signer::Sales => is_sales_admin(app, tg),
        Signer::Report => tg > 0 && crate::monitor::is_admin(app, tg),
    };
    if is {
        Ok(tg)
    } else {
        Err(fail(StatusCode::FORBIDDEN, "admins only"))
    }
}

/// An admin of the report bot, on a page the report bot itself opened
fn report_admin(app: &App, h: &HeaderMap) -> Result<i64, Response> {
    let (tg, by) = signed_by(app, h)?;
    if by == Signer::Report && tg > 0 && crate::monitor::is_admin(app, tg) {
        Ok(tg)
    } else {
        Err(fail(StatusCode::FORBIDDEN, "report bot admins only"))
    }
}

/// GET /tg/api/admin/whoami: whether the page's signer is an admin (the admin pages open with this; the report
/// bot's page cannot call the customer routes)
async fn admin_whoami(State(app): St, h: HeaderMap) -> Response {
    let (tg, by) = match signed_by(&app, &h) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let admin = match by {
        Signer::Sales => is_sales_admin(&app, tg),
        Signer::Report => tg > 0 && crate::monitor::is_admin(&app, tg),
    };
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "admin": admin, "sales": by == Signer::Sales && admin })),
    )
        .into_response()
}

async fn admin_buttons(State(app): St, h: HeaderMap) -> Response {
    if let Err(r) = admin_of(&app, &h) {
        return r;
    }
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(crate::buttons::list(&app)),
    )
        .into_response()
}

async fn admin_buttons_save(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    // the customers' buttons belong to the sales bot: only its admins change them (the report bot only reads)
    let tg = match sales_admin(&app, &h) {
        Ok(t) => t,
        Err(r) => return r,
    };
    if let Err(r) = fresh_nonce(&app, &h, tg) {
        return r;
    }
    match crate::buttons::save(&app, &b) {
        Ok(()) => Json(crate::buttons::list(&app)).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    }
}

/// The paths page: every server abroad with its tunnels and their loss, ping and jitter (read-only)
async fn admin_paths(State(app): St, h: HeaderMap) -> Response {
    if let Err(r) = report_admin(&app, &h) {
        return r;
    }
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(crate::tunnelapi::view(&app)),
    )
        .into_response()
}

/// The only thing the paths page changes: whether the bot sends path alerts (`{"alerts": bool}`).
/// Server offline / online alerts are always sent.
async fn admin_paths_set(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    let tg = match report_admin(&app, &h) {
        Ok(t) => t,
        Err(r) => return r,
    };
    if let Err(r) = fresh_nonce(&app, &h, tg) {
        return r;
    }
    let Some(on) = b["alerts"].as_bool() else {
        return fail(StatusCode::BAD_REQUEST, "alerts: true or false");
    };
    app.db.set("path_alerts", if on { "1" } else { "0" });
    Json(crate::tunnelapi::view(&app)).into_response()
}

/// «Set the emoji» (POST {key} with a one-time nonce: it makes the bot write): the bot asks this admin, in the
/// chat, for the premium emoji of button `key`
async fn admin_ask(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Response {
    let tg = match sales_admin(&app, &h) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let b = match body_of(&raw) {
        Ok(b) => b,
        Err(r) => return r,
    };
    if let Err(r) = fresh_nonce(&app, &h, tg) {
        return r;
    }
    let Some(bot) = crate::bot::running() else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "the bot is off");
    };
    match bot.ask_icon(&field(&b, "key"), Some(tg)).await {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "error": e }))).into_response(),
    }
}

/// Every button, as customers see them, to this admin's chat (POST with a one-time nonce)
async fn admin_preview(State(app): St, h: HeaderMap) -> Response {
    let tg = match sales_admin(&app, &h) {
        Ok(t) => t,
        Err(r) => return r,
    };
    if let Err(r) = fresh_nonce(&app, &h, tg) {
        return r;
    }
    let Some(bot) = crate::bot::running() else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "the bot is off");
    };
    match bot.preview_buttons(Some(tg)).await {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "error": e }))).into_response(),
    }
}

/// The picture of a premium emoji (3.70: fetched with the header like every call; the page shows it as a blob)
async fn admin_emoji(
    State(app): St,
    h: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    if let Err(r) = admin_of(&app, &h) {
        return r;
    }
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|c| c.is_ascii_digit()) {
        return fail(StatusCode::BAD_REQUEST, "id");
    }
    match crate::buttons::emoji_image(&app, &id).await {
        Some((b, kind)) => (
            [
                (header::CONTENT_TYPE, kind),
                (header::CACHE_CONTROL, "private, max-age=86400"),
            ],
            b,
        )
            .into_response(),
        None => fail(StatusCode::NOT_FOUND, "no picture"),
    }
}

/// The Telegram user id of a signed init data, or None when the signature does not match, it is older than
/// `max_age` seconds, or there is no user in it.
pub fn verify(token: &str, init: &str, at: i64, max_age: i64) -> Option<i64> {
    if token.is_empty() || init.is_empty() {
        return None;
    }
    let mut hash = String::new();
    let mut pairs: Vec<(String, String)> = vec![];
    for part in init.split('&') {
        let (k, v) = part.split_once('=')?;
        let v = pct_decode(v);
        if k == "hash" {
            hash = v;
        } else {
            pairs.push((pct_decode(k), v));
        }
    }
    pairs.sort();
    let check = pairs
        .iter()
        .map(|(k, v)| format!("{}={}", k, v))
        .collect::<Vec<_>>()
        .join("\n");
    let mut m = Hmac::<Sha256>::new_from_slice(b"WebAppData").ok()?;
    m.update(token.as_bytes());
    let secret = m.finalize().into_bytes();
    let mut m = Hmac::<Sha256>::new_from_slice(&secret).ok()?;
    m.update(check.as_bytes());
    m.verify_slice(&hex::decode(hash).ok()?).ok()?;
    let get = |k: &str| {
        pairs
            .iter()
            .find(|p| p.0 == k)
            .map(|p| p.1.clone())
            .unwrap_or_default()
    };
    let auth: i64 = get("auth_date").parse().ok()?;
    if at - auth > max_age || auth - at > 300 {
        return None;
    }
    serde_json::from_str::<Value>(&get("user")).ok()?["id"].as_i64()
}

fn fail(code: StatusCode, msg: &str) -> Response {
    (
        code,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "error": msg })),
    )
        .into_response()
}

/// The bot could not message the customer (it was blocked, or Telegram did not answer): nothing was delivered
fn undelivered() -> Response {
    (
        StatusCode::BAD_GATEWAY,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "ok": false, "error": "not delivered" })),
    )
        .into_response()
}

/// Which bot signed a page's init data
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Signer {
    Sales,
    Report,
}

/// The init data of a request: only the `X-Tg-Init` header (at most 4 KiB)
fn init_of(h: &HeaderMap) -> Result<String, Response> {
    let init = h
        .get("x-tg-init")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if init.is_empty() || init.len() > 4096 {
        return Err(fail(
            StatusCode::UNAUTHORIZED,
            "open this page from the bot",
        ));
    }
    Ok(init.to_string())
}

fn paced(h: &HeaderMap) -> Result<(), Response> {
    if !crate::limit::hit("tg", &crate::util::client_ip(h), 120, 60) {
        return Err(fail(
            StatusCode::TOO_MANY_REQUESTS,
            "too many requests, wait a minute",
        ));
    }
    Ok(())
}

/// The Telegram id of a request and the bot that signed it (sales bot first)
fn signed_by(app: &App, h: &HeaderMap) -> Result<(i64, Signer), Response> {
    paced(h)?;
    let init = init_of(h)?;
    if let Some(tg) = verify(&crate::bot::bot_token(app), &init, now(), INIT_MAX_AGE) {
        return Ok((tg, Signer::Sales));
    }
    let mon = crate::monitor::mon_token(app);
    if !mon.is_empty() {
        if let Some(tg) = verify(&mon, &init, now(), INIT_MAX_AGE) {
            return Ok((tg, Signer::Report));
        }
    }
    Err(fail(
        StatusCode::UNAUTHORIZED,
        "open this page from the bot",
    ))
}

/// The customer of a request: init data signed by the SALES bot only (the report bot's never names a customer)
fn who(app: &App, h: &HeaderMap) -> Result<i64, Response> {
    match signed_by(app, h)? {
        (tg, Signer::Sales) if tg > 0 => Ok(tg),
        _ => Err(fail(
            StatusCode::UNAUTHORIZED,
            "open this page from the bot",
        )),
    }
}

/// A change's one-time `X-Tg-Nonce` (16–64 of A-Z a-z 0-9 _ -): kept in SQLite while the init data could still be
/// good, so the same request sent again is refused (409). `tg` is the sender the caller already verified.
fn fresh_nonce(app: &App, h: &HeaderMap, tg: i64) -> Result<(), Response> {
    let n = h
        .get("x-tg-nonce")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if n.len() < 16
        || n.len() > 64
        || !n
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    {
        return Err(fail(StatusCode::BAD_REQUEST, "nonce"));
    }
    let r = app.db.with(|c| {
        c.execute(
            "DELETE FROM tg_nonces WHERE at<?1",
            [now() - INIT_MAX_AGE - 600],
        )?;
        c.execute(
            "INSERT OR IGNORE INTO tg_nonces(nonce, tg_id, at) VALUES(?1, ?2, ?3)",
            rusqlite::params![n, tg, now()],
        )
    });
    match r {
        Ok(1) => Ok(()),
        Ok(_) => Err(fail(StatusCode::CONFLICT, "this request was already sent")),
        Err(_) => Err(fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "the request could not be recorded",
        )),
    }
}

/// The JSON body of a change (at most 16 KiB, an object)
fn body_of(b: &[u8]) -> Result<Value, Response> {
    if b.len() > 16 * 1024 {
        return Err(fail(StatusCode::PAYLOAD_TOO_LARGE, "too large"));
    }
    if b.is_empty() {
        return Ok(json!({}));
    }
    match serde_json::from_slice::<Value>(b) {
        Ok(v) if v.is_object() => Ok(v),
        _ => Err(fail(StatusCode::BAD_REQUEST, "body: a JSON object")),
    }
}

/// A field of a change's body as text ("" when absent; numbers as their digits), at most 64 characters
fn field(b: &Value, k: &str) -> String {
    let v = match &b[k] {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    v.chars().take(64).collect()
}

/// A positive whole number of a change's body (0 when absent or not one)
fn int(b: &Value, k: &str) -> i64 {
    b[k].as_i64()
        .or_else(|| b[k].as_str().and_then(|s| s.trim().parse().ok()))
        .filter(|x| *x > 0)
        .unwrap_or(0)
}

/// One of the customer's own accounts
fn account(app: &App, tg: i64, id: i64) -> Result<User, Response> {
    // anyone else's account is «not found», never «forbidden» (no hint that the number exists)
    app.db
        .user(id)
        .filter(|u| u.tg_id == tg && tg > 0 && id > 0)
        .ok_or_else(|| fail(StatusCode::NOT_FOUND, "account"))
}

/// The page, made once: (plain, gzipped, ETag). The ETag is the SHA-256 of the page, so a new version (or any
/// change of the file) is a new tag
fn page_parts() -> &'static (Vec<u8>, Vec<u8>, String) {
    static P: std::sync::OnceLock<(Vec<u8>, Vec<u8>, String)> = std::sync::OnceLock::new();
    P.get_or_init(|| {
        use sha2::Digest;
        use std::io::Write;
        let html = include_str!("../../assets/bot/miniapp.html")
            .replace("{{V}}", crate::VERSION)
            .into_bytes();
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        let gz = match e.write_all(&html).and_then(|_| e.finish()) {
            Ok(b) => b,
            Err(err) => {
                eprintln!("miniapp: the page is sent without gzip: {}", err);
                vec![]
            }
        };
        let tag = format!("\"{}\"", hex::encode(&Sha256::digest(&html)[..12]));
        (html, gz, tag)
    })
}

/// 3.79: the mini app's Content-Security-Policy: its own inline script and styles, Telegram's WebApp script, its own font,
/// the logo loop, its poster and the ambient music (media of its own origin), premium-emoji blobs, calls only to its
/// own API. No `frame-ancestors`: Telegram Web shows the mini app in a frame.
pub const MINIAPP_CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline' https://telegram.org; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'";

/// 3.74: the page goes gzipped when the WebView takes it, with an ETag: Telegram asks again on every open and an
/// unchanged page is answered 304 (nothing to download). `no-cache` = always asked again, so an update shows at once.
async fn page(h: HeaderMap) -> Response {
    let (plain, gz, tag) = page_parts();
    let fresh = h
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == tag || t.trim() == "*"));
    let mut r = if fresh {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        let takes = h
            .get(header::ACCEPT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.contains("gzip"));
        if takes && !gz.is_empty() {
            ([(header::CONTENT_ENCODING, "gzip")], gz.clone()).into_response()
        } else {
            plain.clone().into_response()
        }
    };
    let hs = r.headers_mut();
    hs.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("text/html; charset=utf-8"),
    );
    hs.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-cache"),
    );
    hs.insert(
        header::VARY,
        header::HeaderValue::from_static("Accept-Encoding"),
    );
    hs.insert(
        header::CONTENT_SECURITY_POLICY,
        header::HeaderValue::from_static(MINIAPP_CSP),
    );
    if let Ok(v) = header::HeaderValue::from_str(tag) {
        hs.insert(header::ETAG, v);
    }
    r
}

/// What the page shows of one account
fn account_json(app: &App, u: &User) -> Value {
    let mut protos: Vec<&str> = vec![];
    let mut servers = vec![];
    for n in crate::api::user_nodes(app, u) {
        let main = crate::api::node_protos(app, u, &n);
        let twin = crate::api::twin_protos(app, u, &n);
        for p in main.iter().chain(twin.iter()) {
            if !protos.contains(p) {
                protos.push(p);
            }
        }
        let cc = crate::exitgeo::cc(app, &n.id);
        let via_iran = crate::direct::through_tunnel(app, &n);
        if !main.is_empty() {
            servers.push(json!({ "name": n.name, "cc": cc, "iran": via_iran, "protocols": main }));
        }
        if !twin.is_empty() {
            servers.push(json!({ "name": n.name, "cc": cc, "iran": true, "protocols": twin }));
        }
    }
    let left = if u.expires_at > 0 {
        ((u.expires_at - now()) as f64 / 86400.0).ceil().max(0.0) as i64
    } else {
        -1
    };
    let (show_v2, show_wg, show_code) = (u.shows_v2(), u.shows_wg(), u.shows_code());
    json!({
        "id": u.id, "name": u.username, "status": u.status(),
        "used_gb": (u.used_gb() * 100.0).round() / 100.0, "limit_gb": u.limit_gb,
        "expires_ts": u.expires_at, "days_left": left, "connections": u.max_conn,
        // the hashed form: the page never shows the account's code inside a link
        "link": format!("{}/sub/h/{}", crate::api::sub_origin(app), crate::sublink::hash_of(app, u)),
        // the lowest tier its protocols make ('basic' = only the V2Ray link: the page leaves out AmneziaWG / WireGuard)
        "service": u.service(),
        // 3.78: the account's tier and, for basic / pro, the upgrades on offer with their trade-in credit (priced here;
        // the page only shows them and sends back the plan's id)
        "tier": u.tier().as_str(), "tier_name": u.tier().label(),
        // 3.85: a free trial renews with any tier's plan; any other account only with its own (`bot::renews_with`)
        "trial": u.notes == "trial",
        "upgrade": upgrade_json(app, u),
        // 3.82: only what the account's tier delivers (an account from before keeps what it had): the V2Ray link
        // (basic), the AmneziaVPN backup and the WireGuard files (pro), the app's code (vip)
        "strict": u.strict, "show": { "v2": show_v2, "wg": show_wg, "code": show_code },
        "page": format!("{}/sub/h/{}", crate::api::sub_origin(app), crate::sublink::hash_of(app, u)),
        "v2link": if show_v2 { crate::api::v2_sub_link(app, u) } else { String::new() },
        "code": if show_code { u.sub_code() } else { String::new() },
        "wg": show_wg && protos.contains(&"wireguard"), "awg": show_wg && protos.contains(&"amneziawg"), "hy2": show_v2 && protos.contains(&"hysteria2"),
        // an AmneziaVPN backup can be made (WireGuard, AmneziaWG or an Xray link the app reads)
        "amz": show_wg && (protos.contains(&"wireguard") || protos.contains(&"amneziawg") || crate::xray::panel::user_links(app, u).iter().any(|(_, l)| crate::amnezia::server(l, "").is_some())),
        // the subscription link, then every Hysteria2 and Xray link (to copy into v2rayNG / Hiddify at once)
        "links": if show_v2 { crate::api::links_text(app, u) } else { None },
        "win": if show_code { crate::api::kanki_win(app, u) } else { String::new() },
        "servers": servers,
        // 3.74: the Kanki app's Android file to download straight from the page (only for a tier that uses it)
        "apk": apk_url(app, u),
    })
}

/// The upgrades of account `u` for the page: what is left of it and each target plan with its price, credit and the
/// price to pay; null when it cannot be upgraded (a trial, VIP already, not active)
fn upgrade_json(app: &App, u: &User) -> Value {
    match crate::upgrade::quotes(&app.db, u, now()) {
        Ok((b, qs)) => json!({
            "days_left": b.remaining_days.floor() as i64, "ratio": (b.ratio * 1000.0).round() / 1000.0,
            "plans": qs.iter().map(|q| q.to_json()).collect::<Vec<_>>(),
        }),
        Err(_) => Value::Null,
    }
}

/// The address of the Kanki app's Android file for this subscriber (`/sub/<code>/app/<abi>`: only a subscriber's
/// code downloads it): the 64-bit build first, else the universal one; "" for a v2ray account or with no file
fn apk_url(app: &App, u: &User) -> String {
    if !u.shows_code() {
        return String::new();
    }
    let files: Vec<crate::apps::AppFile> = crate::apps::list(app)
        .into_iter()
        .filter(|f| !f.tg_only)
        .collect();
    ["arm64-v8a", "universal"]
        .iter()
        .find(|abi| files.iter().any(|f| f.abi == **abi))
        .map(|abi| {
            format!(
                "{}/sub/{}/app/{}",
                crate::api::sub_origin(app),
                u.sub_code(),
                abi
            )
        })
        .unwrap_or_default()
}

/// The running bot (it holds the pending purchases), else a fresh one for what needs only the database
fn bot_of(app: &Arc<App>) -> Option<Arc<crate::bot::Bot>> {
    crate::bot::running().or_else(|| crate::bot::Bot::new(app.clone()))
}

/// The customer's last orders: (id, plan, toman, status, method, created)
fn orders(app: &App, tg: i64) -> Vec<Value> {
    app.db.with(|c| {
        let Ok(mut s) = c.prepare(&format!("SELECT o.id, COALESCE({},''), COALESCE(o.amount,''), COALESCE(o.status,''), COALESCE(o.method,''), COALESCE(o.created,0), COALESCE(o.kind,'') \
            FROM orders o LEFT JOIN plans p ON p.id=o.plan_id WHERE o.tg_id=?1 ORDER BY o.id DESC LIMIT 10", crate::plans::was("o", "name"))) else { return vec![] };
        let rows = s.query_map([tg], |r| Ok(json!({
            "id": r.get::<_, i64>(0)?, "plan": r.get::<_, String>(1)?, "amount": r.get::<_, String>(2)?, "status": r.get::<_, String>(3)?,
            "method": r.get::<_, String>(4)?, "created": r.get::<_, i64>(5)?, "kind": r.get::<_, String>(6)?,
        })));
        match rows {
            Ok(it) => it.filter_map(|x| x.ok()).collect(),
            Err(_) => vec![],
        }
    })
}

/// GET /tg/api/me: every account of the customer, their last orders, and what the shop still needs
async fn me(State(app): St, h: HeaderMap) -> Response {
    let tg = match who(&app, &h) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let list: Vec<Value> = app
        .db
        .users_of_tg(tg)
        .iter()
        .map(|u| account_json(&app, u))
        .collect();
    let bot = bot_of(&app);
    let need_name = bot.as_ref().map(|b| b.needs_name(tg)).unwrap_or(false);
    let trial = bot.as_ref().map(|b| b.trial_open(tg)).unwrap_or(false);
    let apps = !crate::apps::list(&app).is_empty();
    let name_hint = bot
        .as_ref()
        .and_then(|b| b.name_hint(tg))
        .unwrap_or_default();
    let offer = bot.as_ref().map(|b| b.offer_pct(tg)).unwrap_or(0);
    ([(header::CACHE_CONTROL, "no-store")], Json(json!({ "accounts": list, "orders": orders(&app, tg), "need_name": need_name, "name_hint": name_hint, "trial": trial, "offer": offer,
        "brand": crate::bot::brand_raw(&app.db),
        "android_app": apps, "app_link": app.db.get("app_link"), "win_link": app.db.get("win_link"), "support": app.db.get("support"),
        // the page is the sales bot's: only its own admins get its admin pages
        "admin": is_sales_admin(&app, tg) }))).into_response()
}

/// The config name a first purchase or trial needs (sent as `name`), saved as the bot saves it
fn name_ok(bot: &crate::bot::Bot, tg: i64, b: &Value) -> Result<(), Response> {
    if !bot.needs_name(tg) {
        return Ok(());
    }
    // left empty: the name made from the Telegram name, when there is one
    let typed = Some(field(b, "name"))
        .filter(|s| !s.is_empty())
        .or_else(|| bot.name_hint(tg));
    match typed.as_deref() {
        None => Err(fail(StatusCode::BAD_REQUEST, "name")),
        Some(n) => bot.set_name(tg, n).map(|_| ()).map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "bad name", "why": e })),
            )
                .into_response()
        }),
    }
}

/// Who a change is from (sales-bot init data) after its one-time nonce, and its JSON body
fn change(app: &App, h: &HeaderMap, raw: &[u8]) -> Result<(i64, Value), Response> {
    let tg = who(app, h)?;
    let b = body_of(raw)?;
    fresh_nonce(app, h, tg)?;
    Ok((tg, b))
}

/// POST /tg/api/trial {name?}: the free trial, delivered in the chat
async fn trial(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Response {
    let (tg, b) = match change(&app, &h, &raw) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let Some(bot) = bot_of(&app) else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "the bot is off");
    };
    if !bot.trial_open(tg) {
        return fail(StatusCode::FORBIDDEN, "no trial");
    }
    if !bot.mini_gate(tg).await {
        return fail(StatusCode::FORBIDDEN, "join the channel");
    }
    if let Err(r) = name_ok(&bot, tg, &b) {
        return r;
    }
    if !bot.mini_trial(tg).await {
        return undelivered();
    }
    Json(json!({ "ok": true })).into_response()
}

/// POST /tg/api/send {uid, what: amz:i|amz:a|amz:w|cfg:w[:CC]|cfg:a[:CC]|cfg:h|cfg:l|cfg:v|app:a} (l = every link
/// with the subscription, app = the Kanki app files): the bot sends it to the customer's chat
async fn send(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Response {
    let (tg, b) = match change(&app, &h, &raw) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let u = match account(&app, tg, int(&b, "uid")) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let Some(bot) = bot_of(&app) else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "the bot is off");
    };
    let what = field(&b, "what");
    // configs only for a working account, and only what its tier delivers (WireGuard files / the AmneziaVPN backup,
    // or the V2Ray links)
    let kind = what
        .split_once(':')
        .map(|(k, c)| (k, c.split(':').next().unwrap_or("")));
    let allowed = match kind {
        Some(("amz", _)) => crate::bot::delivers(&u, "amz", false),
        Some(("cfg", c)) => crate::bot::delivers(&u, c, false),
        _ => true,
    };
    if !allowed {
        return fail(StatusCode::FORBIDDEN, "not part of this account");
    }
    match what.split_once(':') {
        Some(("amz", p)) => {
            let Some(plat) = crate::amnezia::platform(p) else {
                return fail(StatusCode::BAD_REQUEST, "what");
            };
            let cfgs = crate::api::amnezia_configs(&app, &u).await;
            let Some(file) = crate::amnezia::backup(&cfgs, plat) else {
                return fail(StatusCode::NOT_FOUND, "no WireGuard or AmneziaWG config");
            };
            if !bot.send_amnezia_file(tg, &u, plat, &cfgs, file).await {
                return undelivered();
            }
        }
        // cfg:w:TR / cfg:a:TR = the files of one country; cfg:v = the V2Ray subscription link with how to add it
        Some(("cfg", c))
            if ["w", "a", "h", "l", "v"].contains(&c.split(':').next().unwrap_or(""))
                && c.len() <= 8
                && c.bytes().all(|x| x.is_ascii_alphanumeric() || x == b':') =>
        {
            if !bot.send_configs(tg, "", &u, c).await {
                return undelivered();
            }
        }
        // the Kanki app's install files, as the bot's "download the app" message
        Some(("app", _)) => {
            if !bot.send_app_menu(tg).await {
                return undelivered();
            }
        }
        _ => return fail(StatusCode::BAD_REQUEST, "what"),
    }
    Json(json!({ "ok": true })).into_response()
}

/// POST /tg/api/file {uid, p: i|a|w}: a one-time ticket for the AmneziaVPN backup of one of the caller's own
/// accounts (Telegram's downloadFile then fetches `GET /tg/api/file?t=<ticket>`, which sends no headers)
async fn file_ticket(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Response {
    let (tg, b) = match change(&app, &h, &raw) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let u = match account(&app, tg, int(&b, "uid")) {
        Ok(u) => u,
        Err(r) => return r,
    };
    if !(u.active() && u.shows_wg()) {
        return fail(StatusCode::FORBIDDEN, "not part of this account");
    }
    let p = field(&b, "p");
    if crate::amnezia::platform(&p).is_none() {
        return fail(StatusCode::BAD_REQUEST, "p");
    }
    let t = crate::util::rand_token(32);
    let r = app.db.with(|c| {
        c.execute("DELETE FROM tg_tickets WHERE exp<?1", [now()])?;
        c.execute(
            "INSERT INTO tg_tickets(token, tg_id, uid, p, exp) VALUES(?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![t, tg, u.id, p, now() + TICKET_TTL],
        )
    });
    if r.is_err() {
        return fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "the ticket could not be made",
        );
    }
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "url": format!("{}/tg/api/file?t={}", crate::api::origin(&app), t) })),
    )
        .into_response()
}

/// GET /tg/api/file?t=<ticket>: the AmneziaVPN backup as a download, once, for the account the ticket names
/// (still the ticket holder's own account at the time of the download)
async fn file(State(app): St, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    if let Err(r) = paced(&h) {
        return r;
    }
    let t = q.get("t").map(|s| s.as_str()).unwrap_or("");
    if t.len() < 20 || t.len() > 80 || !t.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return fail(StatusCode::UNAUTHORIZED, "open this page from the bot");
    }
    // taken once: the row goes in the same statement that reads it
    let row: Option<(i64, i64, String, i64)> = app.db.with(|c| {
        c.query_row(
            "DELETE FROM tg_tickets WHERE token=?1 RETURNING tg_id, uid, p, exp",
            [t],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .ok()
    });
    let Some((tg, uid, p, _)) = row.filter(|x| x.3 >= now()) else {
        return fail(StatusCode::UNAUTHORIZED, "this download link has expired");
    };
    let u = match account(&app, tg, uid) {
        Ok(u) => u,
        Err(r) => return r,
    };
    // still a working account of a tier with the backup at the time of the download
    if !(u.active() && u.shows_wg()) {
        return fail(StatusCode::FORBIDDEN, "not part of this account");
    }
    let Some(plat) = crate::amnezia::platform(&p) else {
        return fail(StatusCode::BAD_REQUEST, "p");
    };
    let Some(body) = crate::amnezia::backup(&crate::api::amnezia_configs(&app, &u).await, plat)
    else {
        return fail(StatusCode::NOT_FOUND, "no WireGuard or AmneziaWG config");
    };
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!(
                    "attachment; filename=\"{}\"",
                    crate::amnezia::file_name(&u.username)
                ),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        body,
    )
        .into_response()
}

/// GET /tg/api/shop: the plans on sale (with their button colour) and the custom purchase rules
async fn shop(State(app): St, h: HeaderMap) -> Response {
    let tg = match who(&app, &h) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let mut plans: Vec<Value> = app.db.with(|c| {
        let Ok(mut s) = c.prepare("SELECT id,name,COALESCE(days,0),COALESCE(gb,0),COALESCE(toman,0),COALESCE(conns,1),COALESCE(countries,0),COALESCE(category,''),COALESCE(style,''),COALESCE(service,'vip'),COALESCE(badge,''),COALESCE(old_toman,0) FROM plans WHERE active=1 ORDER BY days, conns, toman") else { return vec![] };
        let rows = s.query_map([], |r| Ok(json!({
            "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "days": r.get::<_, i64>(2)?, "gb": r.get::<_, f64>(3)?,
            "toman": r.get::<_, i64>(4)?, "conns": r.get::<_, i64>(5)?, "countries": r.get::<_, i64>(6)?, "category": r.get::<_, String>(7)?,
            "style": r.get::<_, String>(8)?, "service": r.get::<_, String>(9)?, "badge": r.get::<_, String>(10)?, "old_toman": r.get::<_, i64>(11)?,
        })));
        match rows {
            Ok(it) => it.filter_map(|x| x.ok()).collect(),
            Err(_) => vec![],
        }
    });
    // 4.1: what a running campaign takes off or adds for this customer, worked out here as the bot does at the payment
    let bot = crate::bot::running();
    let offer = bot.as_ref().map(|b| b.offer_pct(tg)).unwrap_or(0);
    for p in plans.iter_mut() {
        let (service, toman) = (
            p["service"].as_str().unwrap_or("vip").to_string(),
            p["toman"].as_i64().unwrap_or(0),
        );
        for (kind, offer) in [("new", offer), ("renew", 0)] {
            let buy = crate::campaign::Buy {
                tg,
                kind,
                service: &service,
                toman,
            };
            let own = crate::campaign::Own {
                offer_pct: offer,
                ..Default::default()
            };
            match app
                .db
                .with(|c| crate::campaign::deal_of(c, &buy, &own, now()))
            {
                Ok(d) => {
                    p["deals"][kind] = json!({ "pct": d.pct, "title": d.title, "bonus": d.bonus_text,
                        "toman": if toman > 0 { crate::appapi::discounted(toman, d.pct) } else { 0 } })
                }
                Err(e) => eprintln!("miniapp: a deal was not worked out: {}", e),
            }
        }
    }
    let on = app.db.on("sales_on");
    // the header's badge: how many servers answer now (only counts, never a name or an address)
    let (up, all): (i64, i64) = app.db.with(|c| c.query_row(
        "SELECT COALESCE(SUM(CASE WHEN online=1 THEN 1 ELSE 0 END),0), COUNT(*) FROM nodes WHERE COALESCE(enabled,1)=1", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((0, 0)));
    let live = json!({ "online": up, "total": all });
    // 3.82: each tier's locations (the servers tagged for it in the panel): flag and Persian name
    let locs: serde_json::Map<String, Value> = crate::access::TIERS
        .iter()
        .map(|t| {
            (
                t.as_str().to_string(),
                Value::Array(
                    crate::api::tier_locations(&app, *t)
                        .into_iter()
                        .map(|(cc, f, n)| json!({ "cc": cc, "flag": f, "fa": n }))
                        .collect(),
                ),
            )
        })
        .collect();
    ([(header::CACHE_CONTROL, "no-store")], Json(json!({ "sales": on, "plans": plans, "custom": crate::shop::custom_json(&app.db), "live": live, "locs": locs, "campaigns": crate::campaign::shown(&app, now()) }))).into_response()
}

/// POST /tg/api/buy {pid} or {svc, gb, days, users} (+ renew: <account>, name): the bot shows that plan and the
/// payment methods in the customer's chat
async fn buy(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Response {
    let (tg, b) = match change(&app, &h, &raw) {
        Ok(x) => x,
        Err(r) => return r,
    };
    if !app.db.on("sales_on") {
        return fail(StatusCode::FORBIDDEN, "sales are off");
    }
    let renew = int(&b, "renew");
    // a renewal names one of the buyer's own accounts (anyone else's is refused, never renewed) and stays in its tier
    let own = if renew > 0 {
        match account(&app, tg, renew) {
            Ok(u) => Some(u),
            Err(r) => return r,
        }
    } else {
        None
    };
    let pid = if int(&b, "pid") > 0 {
        let svc: Option<String> = match app.db.with(|c| {
            rusqlite::OptionalExtension::optional(c.query_row(
                "SELECT COALESCE(service,'vip') FROM plans WHERE id=?1 AND active=1",
                [int(&b, "pid")],
                |r| r.get(0),
            ))
        }) {
            Ok(x) => x,
            Err(e) => {
                eprintln!("miniapp: plan not read: {}", e);
                return fail(StatusCode::SERVICE_UNAVAILABLE, "try again");
            }
        };
        let Some(svc) = svc else {
            return fail(StatusCode::NOT_FOUND, "plan");
        };
        if own
            .as_ref()
            .is_some_and(|u| !crate::bot::renews_with(u, &svc))
        {
            return fail(
                StatusCode::CONFLICT,
                "a renewal stays in its tier; use the upgrade",
            );
        }
        int(&b, "pid")
    } else {
        let svc = Some(field(&b, "svc"))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "vip".into());
        if own
            .as_ref()
            .is_some_and(|u| !crate::bot::renews_with(u, &svc))
        {
            return fail(
                StatusCode::CONFLICT,
                "a renewal stays in its tier; use the upgrade",
            );
        }
        match crate::shop::custom_plan(
            &app.db,
            &svc,
            int(&b, "gb"),
            int(&b, "days"),
            int(&b, "users").max(1),
        ) {
            Ok(id) => id,
            Err(e) => return fail(StatusCode::BAD_REQUEST, &e),
        }
    };
    let Some(bot) = crate::bot::running() else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "the bot is off");
    };
    // the same gates as the bot's buttons: the required channel, and a config name before a new account
    if !bot.mini_gate(tg).await {
        return fail(StatusCode::FORBIDDEN, "join the channel");
    }
    if renew == 0 {
        if let Err(r) = name_ok(&bot, tg, &b) {
            return r;
        }
    }
    if !bot.start_purchase(tg, pid, renew).await {
        return undelivered();
    }
    Json(json!({ "ok": true })).into_response()
}

/// POST /tg/api/upgrade {uid, plan} (3.78): one of the caller's BASIC / PRO accounts up to listed plan `plan` of a
/// higher tier. The price and the trade-in credit are computed here (`crate::upgrade`); a body that carries a price of
/// its own is refused. The bot shows the invoice and the payment methods in the chat.
async fn upgrade(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Response {
    let (tg, b) = match change(&app, &h, &raw) {
        Ok(x) => x,
        Err(r) => return r,
    };
    if ["price", "payable", "credit", "toman", "amount"]
        .iter()
        .any(|k| b.get(*k).is_some())
    {
        return fail(StatusCode::BAD_REQUEST, "the price is set by the panel");
    }
    let u = match account(&app, tg, int(&b, "uid")) {
        Ok(u) => u,
        Err(r) => return r,
    };
    if !app.db.on("sales_on") {
        return fail(StatusCode::FORBIDDEN, "sales are off");
    }
    let plan = int(&b, "plan");
    if let Err(e) = crate::upgrade::quote(&app.db, &u, plan, now()) {
        return fail(StatusCode::CONFLICT, &format!("not upgradable: {}", e));
    }
    let Some(bot) = crate::bot::running() else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "the bot is off");
    };
    match bot.start_upgrade(tg, u.id, plan).await {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => undelivered(),
        Err(e) => fail(StatusCode::BAD_REQUEST, &e),
    }
}

#[cfg(test)]
mod tests {
    /// 3.82: «اشتراک من» gets only what the account's tier delivers: V2Ray the link (no code); آمنزیا و وایرگارد the
    /// backup and the configs page (no V2Ray link, no code); Kanki VPN the code (no link); an account from before 3.82
    /// keeps what it had (the V2Ray link next to its backup)
    #[test]
    fn my_subscription_cards_get_only_their_tier() {
        let app = crate::test_app();
        let info = r#"{"awg_pub":"YXdncHViYXdncHViYXdncHViYXdncHViYXdncHViYXc=","awg_port":"51821","hy2_port":"8443"}"#;
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online) VALUES('de','DE','https://x','198.51.100.8','t','custom',?1,1)", &[&info]).unwrap();
        let mk = |name: &str, svc: &str| {
            let u = app
                .db
                .create_user(name, 10.0, 30, 1, &app.db.service_protocols(svc), "", "", 0)
                .unwrap();
            app.db
                .exec("UPDATE users SET tier=?1 WHERE id=?2", &[&svc, &u.id])
                .unwrap();
            app.db.user(u.id).unwrap()
        };
        let (b, p, v) = (mk("bas", "basic"), mk("pro", "pro"), mk("vip", "vip"));
        let j = |u: &User| account_json(&app, u);
        let (jb, jp, jv) = (j(&b), j(&p), j(&v));
        assert!(
            !jb["v2link"].as_str().unwrap().is_empty()
                && jb["code"] == ""
                && jb["amz"] == false
                && jb["show"]["v2"] == true,
            "{}",
            jb
        );
        assert!(
            jp["v2link"] == ""
                && jp["code"] == ""
                && jp["links"].is_null()
                && jp["amz"] == true
                && jp["show"]["wg"] == true
                && jp["hy2"] == false,
            "{}",
            jp
        );
        assert!(
            jp["page"].as_str().unwrap().contains("/sub/h/")
                && !jp["page"].as_str().unwrap().contains(&p.sub_code()),
            "{}",
            jp
        );
        assert!(
            jv["v2link"] == ""
                && jv["code"] == v.sub_code().as_str()
                && jv["amz"] == false
                && jv["links"].is_null()
                && jv["show"]["code"] == true,
            "{}",
            jv
        );
        assert_eq!(
            (
                jb["tier_name"].as_str(),
                jp["tier_name"].as_str(),
                jv["tier_name"].as_str()
            ),
            (Some("V2Ray"), Some("آمنزیا و وایرگارد"), Some("Kanki VPN"))
        );
        app.db
            .exec(
                "UPDATE users SET protocols='xray,hy2,awg,wg', strict=0 WHERE id=?1",
                &[&p.id],
            )
            .unwrap();
        let old = j(&app.db.user(p.id).unwrap());
        assert!(
            !old["v2link"].as_str().unwrap().is_empty()
                && old["amz"] == true
                && old["code"] == ""
                && old["strict"] == false,
            "{}",
            old
        );
    }

    use super::*;

    #[tokio::test]
    async fn the_page_goes_gzipped_with_an_etag_and_an_unchanged_one_is_not_sent_again() {
        let mut h = HeaderMap::new();
        h.insert(
            header::ACCEPT_ENCODING,
            "gzip, deflate, br".parse().unwrap(),
        );
        let r = page(h.clone()).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.headers()[header::CONTENT_ENCODING], "gzip");
        assert_eq!(r.headers()[header::CACHE_CONTROL], "no-cache");
        let tag = r.headers()[header::ETAG].to_str().unwrap().to_string();
        let body = axum::body::to_bytes(r.into_body(), 1 << 22).await.unwrap();
        let mut plain = String::new();
        std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(&body[..]), &mut plain)
            .unwrap();
        assert!(
            plain.starts_with("<!doctype html>") && plain.len() > body.len() * 2,
            "{} → {}",
            plain.len(),
            body.len()
        );
        // the same tag again: 304 and no body
        h.insert(header::IF_NONE_MATCH, tag.parse().unwrap());
        let r = page(h.clone()).await;
        assert_eq!(r.status(), StatusCode::NOT_MODIFIED);
        assert!(axum::body::to_bytes(r.into_body(), 1024)
            .await
            .unwrap()
            .is_empty());
        // another tag (an older page) and no gzip: the whole page, plain
        let mut h = HeaderMap::new();
        h.insert(header::IF_NONE_MATCH, "\"0000\"".parse().unwrap());
        let r = page(h).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert!(r.headers().get(header::CONTENT_ENCODING).is_none());
    }

    /// init data signed the way Telegram signs it
    fn signed(token: &str, fields: &[(&str, &str)]) -> String {
        let mut f: Vec<(String, String)> = fields
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        f.sort();
        let check = f
            .iter()
            .map(|(k, v)| format!("{}={}", k, v))
            .collect::<Vec<_>>()
            .join("\n");
        let mut m = Hmac::<Sha256>::new_from_slice(b"WebAppData").unwrap();
        m.update(token.as_bytes());
        let secret = m.finalize().into_bytes();
        let mut m = Hmac::<Sha256>::new_from_slice(&secret).unwrap();
        m.update(check.as_bytes());
        let hash = hex::encode(m.finalize().into_bytes());
        let enc = |s: &str| {
            s.bytes()
                .map(|b| {
                    if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                        (b as char).to_string()
                    } else {
                        format!("%{:02X}", b)
                    }
                })
                .collect::<String>()
        };
        let mut out: Vec<String> = fields
            .iter()
            .map(|(k, v)| format!("{}={}", k, enc(v)))
            .collect();
        out.push(format!("hash={}", hash));
        out.join("&")
    }

    /// The gift page is for the sales bot's admins only: a customer and a report-bot admin are refused, the list
    /// shows the accounts (no trials), and a gift needs a sane amount and a one-time key
    #[tokio::test]
    async fn gifts_only_from_the_sales_bots_admins() {
        use tower::ServiceExt;
        let app = crate::test_app();
        let tok = "123456:ABC-test";
        app.db.set("bot_token", tok);
        app.db.set("bot_admins", "500");
        app.db
            .create_user("buyer1", 10.0, 30, 1, "", "", "order #1", 700)
            .unwrap();
        app.db
            .create_user("auto-test", 0.3, 1, 1, "", "", "trial", 701)
            .unwrap();
        let init = |id: i64| {
            signed(
                tok,
                &[
                    ("user", &format!(r#"{{"id":{}}}"#, id)),
                    ("auth_date", &now().to_string()),
                ],
            )
        };
        let call = |id: i64, m: &str, b: Option<Value>| {
            let app = app.clone();
            let init = init(id);
            let m = m.to_string();
            async move {
                let mut r = axum::http::Request::builder()
                    .method(m.as_str())
                    .uri("/tg/api/admin/gift")
                    .header("x-tg-init", init);
                if b.is_some() {
                    r = r.header("content-type", "application/json");
                }
                let r = r
                    .body(axum::body::Body::from(
                        b.map(|x| x.to_string()).unwrap_or_default(),
                    ))
                    .unwrap();
                let res = crate::api::master_router(app).oneshot(r).await.unwrap();
                let st = res.status().as_u16();
                let v: Value = serde_json::from_slice(
                    &axum::body::to_bytes(res.into_body(), 1 << 20)
                        .await
                        .unwrap(),
                )
                .unwrap_or(Value::Null);
                (st, v)
            }
        };
        assert_eq!(call(501, "GET", None).await.0, 403);
        assert_eq!(
            call(
                501,
                "POST",
                Some(json!({"to": "active", "days": 2, "gb": 0, "nonce": "abcdefgh1"}))
            )
            .await
            .0,
            403
        );
        let (st, v) = call(500, "GET", None).await;
        assert_eq!(st, 200, "{}", v);
        let names: Vec<&str> = v["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|a| a["name"].as_str())
            .collect();
        assert_eq!(names, vec!["buyer1"], "no trials in the list");
        // no running bot here: nothing is given (the gift tells each customer, so it needs the bot)
        assert_eq!(
            call(
                500,
                "POST",
                Some(json!({"to": "active", "days": 2, "gb": 0, "nonce": "abcdefgh2"}))
            )
            .await
            .0,
            503
        );
    }

    /// The admin mini app reaches only the bot's own panel routes, only for the sales bot's admins, and only the bot's
    /// settings: never a user, a server, the update source or a panel setting
    #[tokio::test]
    async fn the_admin_mini_app_changes_only_the_bots_own_things() {
        use tower::ServiceExt;
        let app = crate::test_app();
        let tok = "123456:ABC-test";
        app.db.set("bot_token", tok);
        app.db.set("bot_admins", "500");
        app.db.set("panel_name", "Mine");
        let init = |id: i64| {
            signed(
                tok,
                &[
                    ("user", &format!(r#"{{"id":{}}}"#, id)),
                    ("auth_date", &now().to_string()),
                ],
            )
        };
        let call = |id: i64, b: Value| {
            let app = app.clone();
            let init = init(id);
            async move {
                let r = axum::http::Request::builder()
                    .method("POST")
                    .uri("/tg/api/admin/panel")
                    .header("x-tg-init", init)
                    .header("x-tg-nonce", crate::util::rand_token(24))
                    .header("content-type", "application/json")
                    .body(axum::body::Body::from(b.to_string()))
                    .unwrap();
                let res = crate::api::master_router(app).oneshot(r).await.unwrap();
                let st = res.status().as_u16();
                let v: Value = serde_json::from_slice(
                    &axum::body::to_bytes(res.into_body(), 1 << 20)
                        .await
                        .unwrap(),
                )
                .unwrap_or(Value::Null);
                (st, v)
            }
        };
        // a customer, or a route outside the bot's
        assert_eq!(
            call(501, json!({"method": "GET", "path": "/api/settings"}))
                .await
                .0,
            403
        );
        for (m, p) in [
            ("GET", "/api/users"),
            ("POST", "/api/nodes"),
            ("PUT", "/api/plans/../users/1"),
            ("GET", "/api/bot/watch"),
            ("DELETE", "/api/bot"),
        ] {
            assert_eq!(
                call(500, json!({"method": m, "path": p})).await.0,
                403,
                "{} {}",
                m,
                p
            );
        }
        // the bot's settings only: read and written; a panel setting is neither shown nor changed
        let (st, v) = call(500, json!({"method": "PUT", "path": "/api/settings", "body": {"trial_mb": "300", "panel_name": "Hacked", "update_repo": "evil/x"}})).await;
        assert_eq!(st, 200, "{}", v);
        assert_eq!(app.db.get("trial_mb"), "300");
        assert_eq!(app.db.get("panel_name"), "Mine");
        // the same path with a query or other tricks: refused (the filter compares the whole path)
        for p in [
            "/api/settings?a=1",
            "/api/settings#x",
            "/api//settings",
            "/api/settings/",
        ] {
            let (st, _) = call(500, json!({"method": "PUT", "path": p, "body": {"panel_name": "Hacked", "sub_base": "https://evil"}})).await;
            assert!(st == 403 || st == 404 || st == 405, "{} {}", p, st);
            let (_, v) = call(500, json!({"method": "GET", "path": p})).await;
            assert!(v.get("panel_name").is_none(), "{}", p);
        }
        assert_eq!(app.db.get("panel_name"), "Mine");
        // the bot's in-process keys are not a login session (the update source stays a login's)
        let mut h = HeaderMap::new();
        h.insert(
            "authorization",
            format!("Bearer {}", crate::auth::internal_token())
                .parse()
                .unwrap(),
        );
        assert!(crate::auth::check_session(&app, &h).is_err());
        h.insert(
            "authorization",
            format!("Bearer {}", crate::auth::internal_read_token())
                .parse()
                .unwrap(),
        );
        assert!(crate::auth::check_session(&app, &h).is_err());
        let r = axum::http::Request::builder()
            .method("PUT")
            .uri("/api/settings")
            .header(
                "authorization",
                format!("Bearer {}", crate::auth::internal_read_token()),
            )
            .header("content-type", "application/json")
            .body(axum::body::Body::from(r#"{"panel_name":"Hacked"}"#))
            .unwrap();
        assert_eq!(
            crate::api::master_router(app.clone())
                .oneshot(r)
                .await
                .unwrap()
                .status()
                .as_u16(),
            401
        );
        assert_eq!(app.db.get("panel_name"), "Mine");
        // the overview tab (its numbers need users:read; only this one route of the bridge reads users)
        let (st, v) = call(500, json!({"method": "GET", "path": "/api/overview"})).await;
        assert_eq!(st, 200, "{}", v);
        assert_eq!(
            call(500, json!({"method": "GET", "path": "/api/users/1"}))
                .await
                .0,
            403
        );
        let (_, v) = call(500, json!({"method": "GET", "path": "/api/settings"})).await;
        assert_eq!(v["trial_mb"], "300");
        assert!(v.get("panel_name").is_none() && v.get("dns").is_none());
        // plans: added, edited whole, listed
        assert_eq!(call(500, json!({"method": "POST", "path": "/api/plans", "body": {"name": "p50", "gb": 50, "days": 30, "toman": 100000}})).await.0, 200);
        let (_, l) = call(500, json!({"method": "GET", "path": "/api/plans"})).await;
        let id = l[0]["id"].as_i64().unwrap();
        assert_eq!(call(500, json!({"method": "PUT", "path": format!("/api/plans/{}", id), "body": {"gb": 70, "conns": 2, "badge": "🔥", "old_toman": 130000}})).await.0, 200);
        let (_, l) = call(500, json!({"method": "GET", "path": "/api/plans"})).await;
        assert_eq!(
            (
                l[0]["gb"].as_f64(),
                l[0]["conns"].as_i64(),
                l[0]["badge"].as_str(),
                l[0]["old_toman"].as_i64()
            ),
            (Some(70.0), Some(2), Some("🔥"), Some(130000))
        );
        // the shop's price list: a wrong one is refused and changes nothing; a good one is kept whole; the plans come from it
        let (st, _) = call(500, json!({"method": "PUT", "path": "/api/settings", "body": {"pricing": r#"{"margin":500}"#, "trial_mb": "400"}})).await;
        assert_eq!((st, app.db.get("trial_mb").as_str()), (400, "300"));
        let (st, _) = call(500, json!({"method": "PUT", "path": "/api/settings", "body": {"pricing": r#"{"services":{"vip":{"base":60000}}}"#, "game_protocols": "awg,xray"}})).await;
        assert_eq!(st, 200);
        assert_eq!(
            (
                crate::shop::pricing(&app.db).vip.base,
                crate::shop::pricing(&app.db).vip.user
            ),
            (60000.0, 25000.0)
        );
        assert_eq!(app.db.get("game_protocols"), "awg");
        let (st, v) = call(
            500,
            json!({"method": "POST", "path": "/api/plans/standard", "body": {}}),
        )
        .await;
        assert_eq!((st, v["added"].as_i64()), (200, Some(12)));
        assert_eq!(
            call(
                501,
                json!({"method": "POST", "path": "/api/plans/standard", "body": {}})
            )
            .await
            .0,
            403
        );
        // discount codes
        assert_eq!(call(500, json!({"method": "POST", "path": "/api/discounts", "body": {"code": "off20", "percent": 20, "uses": 5}})).await.0, 200);
        let (_, d) = call(500, json!({"method": "GET", "path": "/api/discounts"})).await;
        assert!(d.to_string().contains("OFF20"), "{}", d);
        // the inside key is not a way in from outside: a direct call with any other bearer is refused
        let r = axum::http::Request::builder()
            .uri("/api/settings")
            .header("authorization", "Bearer x")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            crate::api::master_router(app.clone())
                .oneshot(r)
                .await
                .unwrap()
                .status()
                .as_u16(),
            401
        );
    }

    #[test]
    fn only_init_data_signed_with_this_bot_token_names_a_customer() {
        let tok = "123456:ABC-test";
        let user = r#"{"id":777000111,"first_name":"علی","username":"ali_k"}"#;
        let init = signed(
            tok,
            &[
                ("query_id", "AAH"),
                ("user", user),
                ("auth_date", "1000000"),
            ],
        );
        assert_eq!(verify(tok, &init, 1000100, INIT_MAX_AGE), Some(777000111));
        // another bot's token, a changed user, an old one, nothing
        assert_eq!(verify("999:other", &init, 1000100, INIT_MAX_AGE), None);
        assert_eq!(
            verify(
                tok,
                &init.replace("777000111", "777000112"),
                1000100,
                INIT_MAX_AGE
            ),
            None
        );
        assert_eq!(
            verify(tok, &init, 1000000 + INIT_MAX_AGE + 1, INIT_MAX_AGE),
            None
        );
        assert_eq!(verify(tok, "", 1000100, INIT_MAX_AGE), None);
        assert_eq!(verify("", &init, 1000100, INIT_MAX_AGE), None);
        assert_eq!(
            verify(
                tok,
                &init.replace("&hash=", "&hash=00"),
                1000100,
                INIT_MAX_AGE
            ),
            None
        );
    }

    #[test]
    fn the_mini_app_opens_on_the_panel_domain_even_with_the_iran_relay_on() {
        let dir =
            std::env::temp_dir().join(format!("kanki-mini-test-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open(dir.join("kanki.db").to_str().unwrap());
        let env: HashMap<String, String> =
            [("DOMAIN".to_string(), "panel.example.com".to_string())].into();
        let app = App {
            db,
            env,
            hy2_allowed: std::sync::Mutex::new(HashMap::new()),
            limits: std::sync::Mutex::new(HashMap::new()),
            reported: std::sync::Mutex::new(HashMap::new()),
            login_fails: std::sync::Mutex::new(HashMap::new()),
            sync_lock: tokio::sync::Mutex::new(()),
            bot_alive: std::sync::atomic::AtomicI64::new(0),
            http: reqwest::Client::new(),
            http_insecure: reqwest::Client::new(),
            pin_clients: std::sync::Mutex::new(HashMap::new()),
        };
        app.db.set(
            "sub_iran",
            r#"{"server":"ir1","domain":"sub.iran.example","port":2053,"ready":true}"#,
        );
        // the subscription links still go through the Iran relay, the mini app does not
        assert_eq!(
            crate::api::sub_origin(&app),
            "https://sub.iran.example:2053"
        );
        assert_eq!(url(&app), "https://panel.example.com/tg/");
        app.db.set("sub_domain", "sub.example.com");
        assert_eq!(url(&app), "https://sub.example.com/tg/");
    }

    #[test]
    fn every_link_comes_after_the_subscription_link() {
        let dir =
            std::env::temp_dir().join(format!("kanki-links-test-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let env: HashMap<String, String> =
            [("DOMAIN".to_string(), "panel.example.com".to_string())].into();
        let app = App {
            db: crate::db::Db::open(dir.join("kanki.db").to_str().unwrap()),
            env,
            hy2_allowed: std::sync::Mutex::new(HashMap::new()),
            limits: std::sync::Mutex::new(HashMap::new()),
            reported: std::sync::Mutex::new(HashMap::new()),
            login_fails: std::sync::Mutex::new(HashMap::new()),
            sync_lock: tokio::sync::Mutex::new(()),
            bot_alive: std::sync::atomic::AtomicI64::new(0),
            http: reqwest::Client::new(),
            http_insecure: reqwest::Client::new(),
            pin_clients: std::sync::Mutex::new(HashMap::new()),
        };
        let info = json!({"hy2_port": "8443"});
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,info,online) VALUES('local','GERMANY','de1.example.net','','',?1,1)", &[&info.to_string()]).unwrap();
        let u = app
            .db
            .create_user("mahtab87", 10.0, 30, 1, "hy2", "", "", 0)
            .unwrap();
        let t = crate::api::links_text(&app, &u).expect("a Hysteria2 user has links");
        let lines: Vec<&str> = t.lines().collect();
        // hashed (3.65): the code itself is never in the link
        assert_eq!(
            lines[0],
            format!(
                "https://panel.example.com/sub/h/{}/v2",
                crate::sublink::hash_of(&app, &u)
            )
        );
        assert!(!lines[0].contains(&u.code));
        assert!(
            lines.len() >= 2 && lines[1..].iter().all(|l| l.starts_with("hysteria2://")),
            "{}",
            t
        );
        // the same links the subscription itself holds, so the copied configs and the subscription agree
        assert_eq!(
            lines[1..].to_vec(),
            crate::api::v2_links(&app, &u)
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
        );
        // a standard link every V2Box / v2rayNG reads: the password, host:port, a slash, no empty "?", the name
        assert!(
            lines[1].starts_with(&format!("hysteria2://{}@", crate::creds::hy2_pass(&u)))
                && lines[1].ends_with(":8443/#GERMANY")
                && !lines[1].contains('?'),
            "{}",
            t
        );
        // a WireGuard-only account has no such link: no button, no file
        let w = app
            .db
            .create_user("sara12", 10.0, 30, 1, "wg", "", "", 0)
            .unwrap();
        assert!(crate::api::links_text(&app, &w).is_none());
    }

    /// One request to the mini app's API: (status, JSON)
    async fn hit(
        app: &Arc<App>,
        m: &str,
        uri: &str,
        init: Option<&str>,
        nonce: Option<&str>,
        body: Option<Value>,
    ) -> (u16, Value) {
        use tower::ServiceExt;
        let mut r = axum::http::Request::builder().method(m).uri(uri);
        if let Some(i) = init {
            r = r.header("x-tg-init", i);
        }
        if let Some(n) = nonce {
            r = r.header("x-tg-nonce", n);
        }
        if body.is_some() {
            r = r.header("content-type", "application/json");
        }
        let r = r
            .body(axum::body::Body::from(
                body.map(|b| b.to_string()).unwrap_or_default(),
            ))
            .unwrap();
        let res = crate::api::master_router(app.clone())
            .oneshot(r)
            .await
            .unwrap();
        let st = res.status().as_u16();
        let v: Value = serde_json::from_slice(
            &axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap(),
        )
        .unwrap_or(Value::Null);
        (st, v)
    }

    /// 3.85: configs only for a working account and only what its tier delivers; the admin's chat tools are one-time
    /// POSTs; a page link never carries the code
    #[tokio::test]
    async fn configs_follow_the_accounts_state_and_tier() {
        let app = crate::test_app();
        let tok = "123456:SALES-test";
        app.db.set("bot_token", tok);
        app.db.set("bot_admins", "500");
        let init = |id: i64| {
            signed(
                tok,
                &[
                    ("user", &format!(r#"{{"id":{}}}"#, id)),
                    ("auth_date", &now().to_string()),
                ],
            )
        };
        let (me, adm) = (init(700), init(500));
        // a V2Ray (basic) account: no WireGuard files, no AmneziaVPN backup
        let basic = app
            .db
            .create_user("basic1", 10.0, 30, 1, "xray", "", "order #1", 700)
            .unwrap();
        app.db
            .exec(
                "UPDATE users SET tier='basic', strict=1 WHERE id=?1",
                &[&basic.id],
            )
            .unwrap();
        let n = || crate::util::rand_token(24);
        for what in ["amz:i", "cfg:w", "cfg:a:TR"] {
            let (st, v) = hit(
                &app,
                "POST",
                "/tg/api/send",
                Some(&me),
                Some(&n()),
                Some(json!({"uid": basic.id, "what": what})),
            )
            .await;
            assert_eq!(st, 403, "{} {}", what, v);
        }
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/file",
                Some(&me),
                Some(&n()),
                Some(json!({"uid": basic.id, "p": "i"}))
            )
            .await
            .0,
            403
        );
        // a pro account that ran out: nothing either
        let pro = app
            .db
            .create_user("pro1", 10.0, 30, 1, "wg,awg", "", "order #2", 700)
            .unwrap();
        app.db
            .exec(
                "UPDATE users SET tier='pro', strict=1, expires_at=?1 WHERE id=?2",
                &[&(now() - 10), &pro.id],
            )
            .unwrap();
        for what in ["amz:i", "cfg:w"] {
            assert_eq!(
                hit(
                    &app,
                    "POST",
                    "/tg/api/send",
                    Some(&me),
                    Some(&n()),
                    Some(json!({"uid": pro.id, "what": what}))
                )
                .await
                .0,
                403,
                "{}",
                what
            );
        }
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/file",
                Some(&me),
                Some(&n()),
                Some(json!({"uid": pro.id, "p": "i"}))
            )
            .await
            .0,
            403
        );
        // the page's links are the hashed form
        let (_, v) = hit(&app, "GET", "/tg/api/me", Some(&me), None, None).await;
        for a in v["accounts"].as_array().unwrap() {
            assert!(a["link"].as_str().unwrap().contains("/sub/h/"), "{}", a);
        }
        assert_eq!(v["admin"].as_bool(), Some(false));
        // the admin's chat tools: GET is no route, a POST needs a one-time nonce
        assert_eq!(
            hit(&app, "GET", "/tg/api/admin/preview", Some(&adm), None, None)
                .await
                .0,
            405
        );
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/admin/preview",
                Some(&adm),
                None,
                Some(json!({}))
            )
            .await
            .0,
            400
        );
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/admin/ask",
                Some(&me),
                Some(&n()),
                Some(json!({"key": "buy"}))
            )
            .await
            .0,
            403
        );
        let once = n();
        let first = hit(
            &app,
            "POST",
            "/tg/api/admin/ask",
            Some(&adm),
            Some(&once),
            Some(json!({"key": "buy"})),
        )
        .await
        .0;
        assert_eq!(first, 503, "no running bot here");
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/admin/ask",
                Some(&adm),
                Some(&once),
                Some(json!({"key": "buy"}))
            )
            .await
            .0,
            409
        );
    }

    #[test]
    fn every_bot_setting_is_a_panel_setting() {
        for k in super::BOT_KEYS {
            assert!(crate::api::SETTING_KEYS.contains(k), "{}", k);
        }
    }

    /// 3.70: changes are POSTs with a one-time nonce, the init data only in the header, the report bot's init data
    /// names no customer, and nobody reaches another customer's account
    #[tokio::test]
    async fn changes_are_one_time_posts_from_the_sales_bot_only() {
        let app = crate::test_app();
        let (sales, report) = ("123456:SALES-test", "654321:REPORT-test");
        app.db.set("bot_token", sales);
        app.db.set("mon_token", report);
        app.db.set("bot_admins", "500");
        app.db.set("mon_admins", "600");
        app.db.set("sales_on", "1");
        let mine = app
            .db
            .create_user("owner1", 10.0, 30, 1, "wg,awg", "", "order #1", 700)
            .unwrap();
        let theirs = app
            .db
            .create_user("other1", 10.0, 30, 1, "wg,awg", "", "order #2", 701)
            .unwrap();
        let init = |tok: &str, id: i64| {
            signed(
                tok,
                &[
                    ("user", &format!(r#"{{"id":{}}}"#, id)),
                    ("auth_date", &now().to_string()),
                ],
            )
        };
        let me = init(sales, 700);
        // no init data, or init data in the URL (old style): not a customer
        assert_eq!(
            hit(&app, "GET", "/tg/api/me", None, None, None).await.0,
            401
        );
        assert_eq!(
            hit(
                &app,
                "GET",
                &format!("/tg/api/me?init={}", pct_enc(&me)),
                None,
                None,
                None
            )
            .await
            .0,
            401
        );
        assert_eq!(
            hit(&app, "GET", "/tg/api/me", Some(&me), None, None)
                .await
                .0,
            200
        );
        // the report bot's init data never names a customer, even for the same Telegram id
        assert_eq!(
            hit(
                &app,
                "GET",
                "/tg/api/me",
                Some(&init(report, 700)),
                None,
                None
            )
            .await
            .0,
            401
        );
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/send",
                Some(&init(report, 700)),
                Some("n0000000000000000001"),
                Some(json!({"uid": mine.id, "what": "cfg:w"}))
            )
            .await
            .0,
            401
        );
        // an old init data (over an hour) is refused
        let old = signed(
            sales,
            &[
                ("user", r#"{"id":700}"#),
                ("auth_date", &(now() - INIT_MAX_AGE - 5).to_string()),
            ],
        );
        assert_eq!(
            hit(&app, "GET", "/tg/api/me", Some(&old), None, None)
                .await
                .0,
            401
        );
        // the changing routes are POST only
        for p in [
            "/tg/api/buy",
            "/tg/api/trial",
            "/tg/api/send",
            "/tg/api/upgrade",
        ] {
            assert_eq!(
                hit(
                    &app,
                    "GET",
                    &format!("{}?uid={}&what=cfg:w&pid=1", p, mine.id),
                    Some(&me),
                    None,
                    None
                )
                .await
                .0,
                405,
                "{}",
                p
            );
        }
        // without a nonce, with a bad one, and the same one twice
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/send",
                Some(&me),
                None,
                Some(json!({"uid": mine.id, "what": "zz"}))
            )
            .await
            .0,
            400
        );
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/send",
                Some(&me),
                Some("short"),
                Some(json!({"uid": mine.id, "what": "zz"}))
            )
            .await
            .0,
            400
        );
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/send",
                Some(&me),
                Some("nonce-aaaaaaaaaaaa-1"),
                Some(json!({"uid": mine.id, "what": "zz"}))
            )
            .await
            .0,
            400
        );
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/send",
                Some(&me),
                Some("nonce-aaaaaaaaaaaa-1"),
                Some(json!({"uid": mine.id, "what": "zz"}))
            )
            .await
            .0,
            409
        );
        // another customer's account: «not found» on every route (IDOR)
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/send",
                Some(&me),
                Some("nonce-aaaaaaaaaaaa-2"),
                Some(json!({"uid": theirs.id, "what": "cfg:w"}))
            )
            .await
            .0,
            404
        );
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/file",
                Some(&me),
                Some("nonce-aaaaaaaaaaaa-3"),
                Some(json!({"uid": theirs.id, "p": "a"}))
            )
            .await
            .0,
            404
        );
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/upgrade",
                Some(&me),
                Some("nonce-aaaaaaaaaaaa-4"),
                Some(json!({"uid": theirs.id}))
            )
            .await
            .0,
            404
        );
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/buy",
                Some(&me),
                Some("nonce-aaaaaaaaaaaa-5"),
                Some(json!({"pid": 999999, "renew": theirs.id}))
            )
            .await
            .0,
            404
        );
        // 3.78: the upgrade never takes a price from the page, and offers only higher tiers' plans
        crate::shop::curated_once(&app.db);
        let basic = app
            .db
            .create_user("basic1", 30.0, 20, 1, "xray,hy2", "", "", 700)
            .unwrap();
        let plan = |svc: &str| -> i64 {
            app.db.with(|c| c.query_row("SELECT id FROM plans WHERE active=1 AND service=?1 ORDER BY toman DESC LIMIT 1", [svc], |r| r.get(0)).unwrap())
        };
        for (i, k) in ["price", "payable", "credit", "toman"].iter().enumerate() {
            let mut b = json!({"uid": basic.id, "plan": plan("vip")});
            b[*k] = json!(1000);
            assert_eq!(
                hit(
                    &app,
                    "POST",
                    "/tg/api/upgrade",
                    Some(&me),
                    Some(&format!("nonce-upg-aaaaaaaa-{}", i)),
                    Some(b)
                )
                .await
                .0,
                400,
                "{}",
                k
            );
        }
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/upgrade",
                Some(&me),
                Some("nonce-upg-bbbbbbbb-1"),
                Some(json!({"uid": basic.id, "plan": plan("basic")}))
            )
            .await
            .0,
            409
        );
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/upgrade",
                Some(&me),
                Some("nonce-upg-bbbbbbbb-2"),
                Some(json!({"uid": theirs.id, "plan": plan("vip")}))
            )
            .await
            .0,
            404
        );
        assert_eq!(
            app.db.with(|c| c
                .query_row(
                    "SELECT COUNT(*) FROM plans WHERE category LIKE 'upgrade:%'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap()),
            0
        );
        // 3.85: a renewal stays in its account's tier (a listed or a custom plan of another tier is an upgrade)
        assert_eq!(basic.tier(), crate::access::Tier::Basic);
        let plans_before: i64 = app.db.with(|c| {
            c.query_row("SELECT COUNT(*) FROM plans", [], |r| r.get(0))
                .unwrap()
        });
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/buy",
                Some(&me),
                Some("nonce-rnw-aaaaaaaa-1"),
                Some(json!({"pid": plan("vip"), "renew": basic.id}))
            )
            .await
            .0,
            409
        );
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/buy",
                Some(&me),
                Some("nonce-rnw-aaaaaaaa-2"),
                Some(json!({"svc": "vip", "gb": 50, "days": 30, "users": 1, "renew": basic.id}))
            )
            .await
            .0,
            409
        );
        assert_eq!(
            app.db.with(|c| c
                .query_row("SELECT COUNT(*) FROM plans", [], |r| r.get::<_, i64>(0))
                .unwrap()),
            plans_before,
            "no custom plan is made for a refused renewal"
        );
        // the account's upgrades as the page sees them: the higher plans with the panel's own prices
        let (st, v) = hit(&app, "GET", "/tg/api/me", Some(&me), None, None).await;
        let acc = v["accounts"]
            .as_array()
            .or(v["list"].as_array())
            .and_then(|l| l.iter().find(|a| a["id"] == basic.id).cloned())
            .unwrap_or_else(|| panic!("{}", v));
        assert_eq!((st, acc["tier"].as_str()), (200, Some("basic")));
        let ups = acc["upgrade"]["plans"].as_array().unwrap();
        assert_eq!(ups.len(), 8);
        assert!(ups.iter().all(|q| q["tier"] != "basic"
            && q["payable"].as_i64()
                == Some(q["price"].as_i64().unwrap() - q["credit"].as_i64().unwrap())));
        // a body that is not an object, or too big
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/send",
                Some(&me),
                Some("nonce-aaaaaaaaaaaa-6"),
                Some(json!([1, 2]))
            )
            .await
            .0,
            400
        );
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/send",
                Some(&me),
                Some("nonce-aaaaaaaaaaaa-7"),
                Some(json!({"x": "y".repeat(20_000)}))
            )
            .await
            .0,
            413
        );
    }

    /// 3.70: the AmneziaVPN backup is fetched with a one-time ticket of the caller's own account
    #[tokio::test]
    async fn the_backup_download_is_a_one_time_ticket_of_ones_own_account() {
        let app = crate::test_app();
        let tok = "123456:SALES-test";
        app.db.set("bot_token", tok);
        let mine = app
            .db
            .create_user("owner2", 10.0, 30, 1, "wg,awg", "", "order #1", 710)
            .unwrap();
        let me = signed(
            tok,
            &[("user", r#"{"id":710}"#), ("auth_date", &now().to_string())],
        );
        // the old URL with the init data in it: refused
        assert_eq!(
            hit(
                &app,
                "GET",
                &format!("/tg/api/file?uid={}&p=a&init={}", mine.id, pct_enc(&me)),
                None,
                None,
                None
            )
            .await
            .0,
            401
        );
        let (st, v) = hit(
            &app,
            "POST",
            "/tg/api/file",
            Some(&me),
            Some("ticket-aaaaaaaaaaaa-1"),
            Some(json!({"uid": mine.id, "p": "a"})),
        )
        .await;
        assert_eq!(st, 200, "{}", v);
        let url = v["url"].as_str().unwrap().to_string();
        let t = url.split("t=").nth(1).unwrap().to_string();
        assert!(!url.contains(&mine.code) && t.len() >= 20);
        // the first use takes it (no config on this test panel: 404, but the ticket is used), the second is refused
        let first = hit(
            &app,
            "GET",
            &format!("/tg/api/file?t={}", t),
            None,
            None,
            None,
        )
        .await
        .0;
        assert!(first == 200 || first == 404, "{}", first);
        assert_eq!(
            hit(
                &app,
                "GET",
                &format!("/tg/api/file?t={}", t),
                None,
                None,
                None
            )
            .await
            .0,
            401
        );
        // a made-up or expired ticket
        assert_eq!(
            hit(
                &app,
                "GET",
                "/tg/api/file?t=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                None,
                None,
                None
            )
            .await
            .0,
            401
        );
        app.db.with(|c| c.execute("INSERT INTO tg_tickets(token,tg_id,uid,p,exp) VALUES('BBBBBBBBBBBBBBBBBBBBBBBB',710,?1,'a',?2)", rusqlite::params![mine.id, now() - 1])).unwrap();
        assert_eq!(
            hit(
                &app,
                "GET",
                "/tg/api/file?t=BBBBBBBBBBBBBBBBBBBBBBBB",
                None,
                None,
                None
            )
            .await
            .0,
            401
        );
        // a ticket of an account that changed hands meanwhile gives nothing
        let (_, v) = hit(
            &app,
            "POST",
            "/tg/api/file",
            Some(&me),
            Some("ticket-aaaaaaaaaaaa-2"),
            Some(json!({"uid": mine.id, "p": "a"})),
        )
        .await;
        let t = v["url"]
            .as_str()
            .unwrap()
            .split("t=")
            .nth(1)
            .unwrap()
            .to_string();
        app.db
            .exec("UPDATE users SET tg_id=999 WHERE id=?1", &[&mine.id])
            .unwrap();
        assert_eq!(
            hit(
                &app,
                "GET",
                &format!("/tg/api/file?t={}", t),
                None,
                None,
                None
            )
            .await
            .0,
            404
        );
    }

    /// 3.70: an admin route checks the numeric id against the list of the bot that SIGNED the page, and the bridge
    /// takes no encoded or traversing path
    #[tokio::test]
    async fn admin_routes_check_the_signing_bots_own_admins() {
        let app = crate::test_app();
        let (sales, report) = ("123456:SALES-test", "654321:REPORT-test");
        app.db.set("bot_token", sales);
        app.db.set("mon_token", report);
        app.db.set("bot_admins", "500, x, -1");
        app.db.set("mon_admins", "600");
        let init = |tok: &str, id: i64| {
            signed(
                tok,
                &[
                    ("user", &format!(r#"{{"id":{}}}"#, id)),
                    ("auth_date", &now().to_string()),
                ],
            )
        };
        // the report bot's admin reads the paths page; the sales bot's admin signed by the report bot does not
        assert_eq!(
            hit(
                &app,
                "GET",
                "/tg/api/admin/paths",
                Some(&init(report, 600)),
                None,
                None
            )
            .await
            .0,
            200
        );
        assert_eq!(
            hit(
                &app,
                "GET",
                "/tg/api/admin/paths",
                Some(&init(report, 500)),
                None,
                None
            )
            .await
            .0,
            403
        );
        assert_eq!(
            hit(
                &app,
                "GET",
                "/tg/api/admin/paths",
                Some(&init(sales, 600)),
                None,
                None
            )
            .await
            .0,
            403
        );
        assert_eq!(
            hit(
                &app,
                "GET",
                "/tg/api/admin/paths",
                Some(&init(sales, -1)),
                None,
                None
            )
            .await
            .0,
            403
        );
        let (_, v) = hit(
            &app,
            "GET",
            "/tg/api/admin/whoami",
            Some(&init(report, 600)),
            None,
            None,
        )
        .await;
        assert_eq!(
            (v["admin"].as_bool(), v["sales"].as_bool()),
            (Some(true), Some(false))
        );
        // the sales bot's own routes: never from the report bot, even for an id in both lists
        app.db.set("mon_admins", "600,500");
        assert_eq!(
            hit(
                &app,
                "GET",
                "/tg/api/admin/gift",
                Some(&init(report, 500)),
                None,
                None
            )
            .await
            .0,
            403
        );
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/admin/panel",
                Some(&init(report, 500)),
                Some("bridge-aaaaaaaaaaa-1"),
                Some(json!({"method": "GET", "path": "/api/plans"}))
            )
            .await
            .0,
            403
        );
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/admin/buttons",
                Some(&init(report, 600)),
                Some("bridge-aaaaaaaaaaa-2"),
                Some(json!({"buttons": {}}))
            )
            .await
            .0,
            403
        );
        // a change through the bridge needs its one-time nonce
        let a = init(sales, 500);
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/admin/panel",
                Some(&a),
                None,
                Some(
                    json!({"method": "PUT", "path": "/api/settings", "body": {"trial_mb": "200"}})
                )
            )
            .await
            .0,
            400
        );
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/admin/panel",
                Some(&a),
                Some("bridge-aaaaaaaaaaa-3"),
                Some(
                    json!({"method": "PUT", "path": "/api/settings", "body": {"trial_mb": "200"}})
                )
            )
            .await
            .0,
            200
        );
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/admin/panel",
                Some(&a),
                Some("bridge-aaaaaaaaaaa-3"),
                Some(
                    json!({"method": "PUT", "path": "/api/settings", "body": {"trial_mb": "250"}})
                )
            )
            .await
            .0,
            409
        );
        assert_eq!(app.db.get("trial_mb"), "200");
        // encoded or traversing paths never reach a route
        for p in [
            "/api/plans/%2e%2e/users",
            "/api/plans/..%2fusers",
            "/api/plans/1/../../users",
            "/api/plans/1%2F..%2F..%2Fusers",
            "/api/discounts/a/b",
            "/api/plans/\\..\\users",
            "/api/plans/1?x",
            "/api/settings%00",
            "/api/plans/1.json",
        ] {
            assert!(
                !bridge_ok("DELETE", p) && !bridge_ok("PUT", p) && !bridge_ok("GET", p),
                "{}",
                p
            );
        }
        assert!(
            bridge_ok("DELETE", "/api/plans/12") && bridge_ok("DELETE", "/api/discounts/OFF20")
        );
        // an emoji id is digits only
        assert_eq!(
            hit(
                &app,
                "GET",
                "/tg/api/admin/emoji/..%2f..%2fetc",
                Some(&a),
                None,
                None
            )
            .await
            .0,
            400
        );
    }

    fn pct_enc(s: &str) -> String {
        s.bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() {
                    (b as char).to_string()
                } else {
                    format!("%{:02X}", b)
                }
            })
            .collect()
    }
}
