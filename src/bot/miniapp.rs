//! The bot's mini app (Telegram Web App), for customers: every account they bought (data, days, links, servers), the shop
//! with its custom plan, the guide and their orders. Everything it starts goes on in the chat: a purchase shows its payment
//! there, a config is sent there. The owner's side is the chat alone; nothing here belongs to an admin.
//!
//! Who is asking comes only from Telegram's signed init data (`Telegram.WebApp.initData`), checked with the sales bot's
//! token (core.telegram.org/bots/webapps, "Validating data received via the Mini App"): it comes in the `X-Tg-Init` header
//! only (never in a URL, where proxies and logs keep it) and is good for `INIT_MAX_AGE`. A customer sees only the accounts
//! with their own Telegram id. Every call that changes something is a POST with a one-time `X-Tg-Nonce` kept in SQLite (a
//! replayed request is refused). The AmneziaVPN backup is downloaded with a one-time ticket (`/tg/api/file` POST → `?t=`):
//! Telegram's downloadFile cannot send headers, and the ticket names one account of the caller, for 2 minutes, once.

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

/// How long a signed init data stays good (Telegram signs it when the mini app opens)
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
        .route("/tg/api/shop", get(shop))
        .route("/tg/api/send", post(send))
        .route("/tg/api/file", get(file).post(file_ticket))
        .route("/tg/api/buy", post(buy))
        .route("/tg/api/trial", post(trial))
        .route("/tg/api/upgrade", post(upgrade))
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

/// The customer of a request: the Telegram id of its signed init data (the `X-Tg-Init` header, at most 4 KiB)
fn who(app: &App, h: &HeaderMap) -> Result<i64, Response> {
    paced(h)?;
    h.get("x-tg-init")
        .and_then(|v| v.to_str().ok())
        .filter(|x| x.len() <= 4096)
        .and_then(|x| verify(&crate::bot::bot_token(app), x, now(), INIT_MAX_AGE))
        .filter(|tg| *tg > 0)
        .ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "open this page from the bot"))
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
            .replace("{{CSS}}", include_str!("../../assets/bot/miniapp.css"))
            .replace("{{JS}}", include_str!("../../assets/bot/miniapp.js"))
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

/// The mini app's Content-Security-Policy: its own inline script and styles, Telegram's WebApp script, its own font,
/// premium-emoji blobs, calls only to its own API; nothing that plays. No `frame-ancestors`: Telegram Web shows
/// the mini app in a frame.
pub const MINIAPP_CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline' https://telegram.org; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'none'; font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'";

/// The page goes gzipped when the WebView takes it, with an ETag: Telegram asks again on every open and an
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

/// What the page shows of one account. What its tier delivers is empty when it is not its own: the V2Ray link (`v2link`),
/// the WireGuard side (`wg`, `awg`, `amz`), the app's code (`code`); an account from before the tiers keeps what it had.
fn account_json(app: &App, u: &User) -> Value {
    let (v2, wg, code) = (u.shows_v2(), u.shows_wg(), u.shows_code());
    let mut protos: Vec<&str> = vec![];
    let mut servers = vec![];
    for n in crate::api::user_nodes(app, u) {
        let cc = crate::exitgeo::cc(app, &n.id);
        let ways = [
            (
                crate::api::node_protos(app, u, &n),
                crate::direct::through_tunnel(app, &n),
            ),
            (crate::api::twin_protos(app, u, &n), true),
        ];
        for (list, iran) in ways {
            if list.is_empty() {
                continue;
            }
            servers.push(json!({ "name": n.name, "cc": cc, "iran": iran, "protocols": list }));
            protos.extend(list);
        }
    }
    let has = |p: &str| protos.contains(&p);
    let days_left = if u.expires_at > 0 {
        ((u.expires_at - now()) as f64 / 86400.0).ceil().max(0.0) as i64
    } else {
        -1
    };
    // an AmneziaVPN backup can be made of WireGuard, AmneziaWG or an Xray link the app reads
    let amz = wg
        && (has("wireguard")
            || has("amneziawg")
            || crate::xray::panel::links_meta(app, u)
                .iter()
                .any(|m| crate::amnezia::server(&m.link, "").is_some()));
    // the hashed form: a link never shows the account's code
    let page = crate::api::account_link(app, u);
    json!({
        "id": u.id, "name": u.username, "status": u.status(), "tier": u.tier().as_str(),
        // a free trial renews with any tier's plan, any other account only with its own (`bot::renews_with`)
        "trial": u.notes == "trial",
        "used_gb": (u.used_gb() * 100.0).round() / 100.0, "limit_gb": u.limit_gb,
        "start_ts": app.db.period_start(u), "expires_ts": u.expires_at, "days_left": days_left, "connections": u.max_conn,
        "v2link": if v2 { page.clone() } else { String::new() },
        "code": if code { u.sub_code() } else { String::new() },
        "wg": wg && has("wireguard"), "awg": wg && has("amneziawg"), "amz": amz,
        "page": page,
        "app": if code { [apk_url(app, u), crate::api::kanki_win(app, u)] } else { Default::default() },
        "upgrade": upgrade_json(app, u),
        "servers": servers,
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

/// The customer's last ten orders
fn orders(app: &App, tg: i64) -> Vec<Value> {
    let sql = format!(
        "SELECT o.id, COALESCE({},''), COALESCE(o.amount,''), COALESCE(o.status,''), COALESCE(o.created,0), COALESCE(o.kind,'')
           FROM orders o LEFT JOIN plans p ON p.id=o.plan_id WHERE o.tg_id=?1 ORDER BY o.id DESC LIMIT 10",
        crate::plans::was("o", "name")
    );
    let read = app.db.with(|c| {
        c.prepare(&sql)?
            .query_map([tg], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?, "plan": r.get::<_, String>(1)?, "amount": r.get::<_, String>(2)?,
                    "status": r.get::<_, String>(3)?, "created": r.get::<_, i64>(4)?, "kind": r.get::<_, String>(5)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<Value>>>()
    });
    read.unwrap_or_else(|e| {
        eprintln!("miniapp: the orders of {} were not read: {}", tg, e);
        vec![]
    })
}

/// GET /tg/api/me: every account of the customer, their last orders, and what the page still needs to know of them
async fn me(State(app): St, h: HeaderMap) -> Result<Response, Response> {
    let tg = who(&app, &h)?;
    let list: Vec<Value> = app
        .db
        .users_of_tg(tg)
        .iter()
        .map(|u| account_json(&app, u))
        .collect();
    let bot = crate::bot::running();
    let bot = bot.as_ref();
    Ok(fresh(json!({
        "accounts": list, "orders": orders(&app, tg), "brand": crate::bot::brand_raw(&app.db),
        "need_name": bot.is_some_and(|b| b.needs_name(tg)), "name_hint": bot.and_then(|b| b.name_hint(tg)).unwrap_or_default(),
        "trial": bot.is_some_and(|b| b.trial_open(tg)), "offer": bot.map_or(0, |b| b.offer(tg).0),
        // a receipt the owner has not decided on yet: nothing else is bought until then
        "in_review": bot.is_some_and(|b| b.in_review(tg)),
        // the tutorials the owner made in the bot, with the app and the device each is about
        "lessons": bot.map(|b| b.lessons()).unwrap_or_default(),
        "android_app": !crate::apps::list(&app).is_empty(), "app_link": crate::api::app_link(&app), "support": app.db.get("support"),
    })))
}

/// A page's data, never kept by anything between
fn fresh(v: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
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

/// The bot that is running: a purchase must go to its list, and only it answers in the chat
fn live_bot() -> Result<Arc<crate::bot::Bot>, Response> {
    crate::bot::running().ok_or_else(|| fail(StatusCode::SERVICE_UNAVAILABLE, "the bot is off"))
}

/// The bot, once it may sell to this customer: sales are open, no receipt of theirs waits, and they are in the required
/// channel (the chat's own buttons ask the same)
async fn seller(app: &App, tg: i64) -> Result<Arc<crate::bot::Bot>, Response> {
    if !app.db.on("sales_on") {
        return Err(fail(StatusCode::FORBIDDEN, "sales are off"));
    }
    let bot = live_bot()?;
    if bot.in_review(tg) {
        return Err(fail(StatusCode::CONFLICT, "receipt in review"));
    }
    if !bot.mini_gate(tg).await {
        return Err(fail(StatusCode::FORBIDDEN, "join the channel"));
    }
    Ok(bot)
}

/// What a change answers: it is in the chat now, or the bot could not write there
fn sent(ok: bool) -> Response {
    if ok {
        Json(json!({ "ok": true })).into_response()
    } else {
        undelivered()
    }
}

/// POST /tg/api/trial {name?}: the free trial, delivered in the chat
async fn trial(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Result<Response, Response> {
    let (tg, b) = change(&app, &h, &raw)?;
    let bot = live_bot()?;
    if !bot.trial_open(tg) {
        return Err(fail(StatusCode::FORBIDDEN, "no trial"));
    }
    if !bot.mini_gate(tg).await {
        return Err(fail(StatusCode::FORBIDDEN, "join the channel"));
    }
    name_ok(&bot, tg, &b)?;
    Ok(sent(bot.trial(tg, tg, 0).await))
}

/// POST /tg/api/send {uid, what}: one thing of an account, sent to its customer's chat. `what` is `amz:i|a|w` (the
/// AmneziaVPN backup), `cfg:w|a[:CC]` (WireGuard / AmneziaWG files, of one country), `cfg:v` (the V2Ray link with how to add
/// it). What the education center shows needs no account: `app:a` (the Kanki app's download page), `ed:a|i|d` (the steps on
/// Android, iPhone, Windows and Mac) and `gd:<id>` (one tutorial).
async fn send(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Result<Response, Response> {
    let (tg, b) = change(&app, &h, &raw)?;
    let what = field(&b, "what");
    let (kind, code) = what
        .split_once(':')
        .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "what"))?;
    if ["app", "ed", "gd"].contains(&kind) {
        let known = live_bot()?.send_lesson(tg, kind, code).await;
        return known
            .map(sent)
            .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "what"));
    }
    let u = account(&app, tg, int(&b, "uid"))?;
    let first = code.split(':').next().unwrap_or("");
    // configs only for a working account, and only what its tier delivers
    let part = if kind == "amz" { "amz" } else { first };
    if !crate::bot::delivers(&u, part, false) {
        return Err(fail(StatusCode::FORBIDDEN, "not part of this account"));
    }
    let bot = live_bot()?;
    match kind {
        "amz" => {
            let plat = crate::amnezia::platform(code)
                .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "what"))?;
            let cfgs = crate::api::amnezia_configs(&app, &u).await;
            let file = crate::amnezia::backup(&cfgs, plat).ok_or_else(no_config)?;
            Ok(sent(bot.send_amnezia_file(tg, &u, &cfgs, file).await))
        }
        "cfg"
            if ["w", "a", "v"].contains(&first)
                && code.len() <= 8
                && code.bytes().all(|x| x.is_ascii_alphanumeric() || x == b':') =>
        {
            Ok(sent(bot.send_configs(tg, "", &u, code).await))
        }
        _ => Err(fail(StatusCode::BAD_REQUEST, "what")),
    }
}

fn no_config() -> Response {
    fail(StatusCode::NOT_FOUND, "no WireGuard or AmneziaWG config")
}

/// POST /tg/api/file {uid, p: i|a|w}: a one-time ticket for the AmneziaVPN backup of one of the caller's own
/// accounts (Telegram's downloadFile then fetches `GET /tg/api/file?t=<ticket>`, which sends no headers)
async fn file_ticket(
    State(app): St,
    h: HeaderMap,
    raw: axum::body::Bytes,
) -> Result<Response, Response> {
    let (tg, b) = change(&app, &h, &raw)?;
    let u = with_backup(&app, tg, int(&b, "uid"))?;
    let p = field(&b, "p");
    if crate::amnezia::platform(&p).is_none() {
        return Err(fail(StatusCode::BAD_REQUEST, "p"));
    }
    let t = crate::util::rand_token(32);
    app.db
        .with(|c| {
            c.execute("DELETE FROM tg_tickets WHERE exp<?1", [now()])?;
            c.execute(
                "INSERT INTO tg_tickets(token, tg_id, uid, p, exp) VALUES(?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![t, tg, u.id, p, now() + TICKET_TTL],
            )
        })
        .map_err(|e| {
            eprintln!("miniapp: a download ticket was not written: {}", e);
            fail(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the ticket could not be made",
            )
        })?;
    Ok(fresh(
        json!({ "url": format!("{}/tg/api/file?t={}", crate::api::origin(&app), t) }),
    ))
}

/// One of the caller's own accounts that works now and whose tier has the backup
fn with_backup(app: &App, tg: i64, id: i64) -> Result<User, Response> {
    let u = account(app, tg, id)?;
    if !(u.active() && u.shows_wg()) {
        return Err(fail(StatusCode::FORBIDDEN, "not part of this account"));
    }
    Ok(u)
}

/// GET /tg/api/file?t=<ticket>: the AmneziaVPN backup as a download, once, for the account the ticket names
/// (still the ticket holder's own working account at the time of the download)
async fn file(
    State(app): St,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Response, Response> {
    paced(&h)?;
    // taken once: the row goes in the same statement that reads it
    let t = q.get("t").map(|s| s.as_str()).unwrap_or("");
    let row: Option<(i64, i64, String, i64)> = app
        .db
        .with(|c| {
            rusqlite::OptionalExtension::optional(c.query_row(
                "DELETE FROM tg_tickets WHERE token=?1 RETURNING tg_id, uid, p, exp",
                [t],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            ))
        })
        .unwrap_or_else(|e| {
            eprintln!("miniapp: a download ticket was not read: {}", e);
            None
        });
    let Some((tg, uid, p, _)) = row.filter(|x| x.3 >= now()) else {
        return Err(fail(
            StatusCode::UNAUTHORIZED,
            "this download link has expired",
        ));
    };
    let u = with_backup(&app, tg, uid)?;
    let plat = crate::amnezia::platform(&p).ok_or_else(|| fail(StatusCode::BAD_REQUEST, "p"))?;
    let body = crate::amnezia::backup(&crate::api::amnezia_configs(&app, &u).await, plat)
        .ok_or_else(no_config)?;
    let name = crate::amnezia::file_name(&u.username);
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", name),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        body,
    )
        .into_response())
}

/// GET /tg/api/shop: the plans on sale, the custom plan's rules, each tier's locations and how many servers answer now
/// (only counts, never a name or an address)
async fn shop(State(app): St, h: HeaderMap) -> Result<Response, Response> {
    who(&app, &h)?;
    let read = app.db.with(|c| {
        let mut s = c.prepare("SELECT id,COALESCE(days,0),COALESCE(gb,0),COALESCE(toman,0),COALESCE(conns,1),COALESCE(service,'vip'),COALESCE(badge,''),COALESCE(old_toman,0) FROM plans WHERE active=1 ORDER BY days, gb, conns, toman")?;
        let plans = s
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?, "days": r.get::<_, i64>(1)?, "gb": r.get::<_, f64>(2)?, "toman": r.get::<_, i64>(3)?,
                    "conns": r.get::<_, i64>(4)?, "service": r.get::<_, String>(5)?, "badge": r.get::<_, String>(6)?, "old_toman": r.get::<_, i64>(7)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<Value>>>()?;
        let up: (i64, i64) = c.query_row(
            "SELECT COALESCE(SUM(online=1),0), COUNT(*) FROM nodes WHERE COALESCE(enabled,1)=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok::<_, rusqlite::Error>((plans, up))
    });
    let (plans, (up, all)) = match read {
        Ok(x) => x,
        Err(e) => {
            eprintln!("miniapp: the shop was not read: {}", e);
            return Err(fail(StatusCode::SERVICE_UNAVAILABLE, "try again"));
        }
    };
    let locs: serde_json::Map<String, Value> = crate::access::TIERS
        .iter()
        .map(|t| {
            let l: Vec<Value> = crate::api::tier_locations(&app, *t)
                .into_iter()
                .map(|(_, flag, fa)| json!({ "flag": flag, "fa": fa }))
                .collect();
            (t.as_str().to_string(), Value::Array(l))
        })
        .collect();
    Ok(fresh(json!({
        "sales": app.db.on("sales_on"), "plans": plans, "custom": crate::shop::custom_json(&app.db),
        "live": { "online": up, "total": all }, "locs": locs,
    })))
}

/// POST /tg/api/buy {pid} or {svc, gb, days, users} (+ renew: <account>, name): the bot shows that plan and the
/// payment methods in the customer's chat
async fn buy(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Result<Response, Response> {
    let (tg, b) = change(&app, &h, &raw)?;
    // a renewal names one of the buyer's own accounts (anyone else's is refused, never renewed)
    let own = match int(&b, "renew") {
        0 => None,
        id => Some(account(&app, tg, id)?),
    };
    let listed = int(&b, "pid");
    let svc = if listed > 0 {
        plan_service(&app, listed)?
    } else {
        field(&b, "svc")
    };
    // a renewal stays in its account's tier
    if own
        .as_ref()
        .is_some_and(|u| !crate::bot::renews_with(u, &svc))
    {
        return Err(fail(
            StatusCode::CONFLICT,
            "a renewal stays in its tier; use the upgrade",
        ));
    }
    let bot = seller(&app, tg).await?;
    // a new account needs its name first
    if own.is_none() {
        name_ok(&bot, tg, &b)?;
    }
    let pid = if listed > 0 {
        listed
    } else {
        let (gb, days, users) = (int(&b, "gb"), int(&b, "days"), int(&b, "users").max(1));
        crate::shop::custom_plan(&app.db, &svc, gb, days, users)
            .map_err(|e| fail(StatusCode::BAD_REQUEST, &e))?
    };
    Ok(sent(
        bot.start_purchase(tg, pid, own.map_or(0, |u| u.id)).await,
    ))
}

/// The tier of a plan on sale
fn plan_service(app: &App, pid: i64) -> Result<String, Response> {
    let read = app.db.with(|c| {
        rusqlite::OptionalExtension::optional(c.query_row(
            "SELECT COALESCE(service,'vip') FROM plans WHERE id=?1 AND active=1",
            [pid],
            |r| r.get(0),
        ))
    });
    match read {
        Ok(Some(x)) => Ok(x),
        Ok(None) => Err(fail(StatusCode::NOT_FOUND, "plan")),
        Err(e) => {
            eprintln!("miniapp: plan not read: {}", e);
            Err(fail(StatusCode::SERVICE_UNAVAILABLE, "try again"))
        }
    }
}

/// POST /tg/api/upgrade {uid, plan}: one of the caller's own accounts up to a listed plan of a higher tier. The price and the
/// trade-in credit are computed here (`crate::upgrade`); a body that carries a price of its own is refused. The bot shows the
/// invoice and the payment methods in the chat.
async fn upgrade(
    State(app): St,
    h: HeaderMap,
    raw: axum::body::Bytes,
) -> Result<Response, Response> {
    let (tg, b) = change(&app, &h, &raw)?;
    if ["price", "payable", "credit", "toman", "amount"]
        .iter()
        .any(|k| b.get(*k).is_some())
    {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "the price is set by the panel",
        ));
    }
    let u = account(&app, tg, int(&b, "uid"))?;
    let plan = int(&b, "plan");
    crate::upgrade::quote(&app.db, &u, plan, now())
        .map_err(|e| fail(StatusCode::CONFLICT, &format!("not upgradable: {}", e)))?;
    let bot = seller(&app, tg).await?;
    let shown = bot
        .start_upgrade(tg, u.id, plan)
        .await
        .map_err(|e| fail(StatusCode::BAD_REQUEST, &e))?;
    Ok(sent(shown))
}

#[cfg(test)]
#[path = "miniapp_tests.rs"]
mod tests;
