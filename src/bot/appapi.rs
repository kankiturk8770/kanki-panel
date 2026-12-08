//! 3.77: the Kanki Android app's own API (`/api/app/*`), open to the app without a panel login and limited per address
//! (`limit::public_path_limit`):
//!
//! - `GET  /api/app/catalog`: the brand, the bot, whether TON is on, the four listed plans, the custom price list, the APK.
//! - `POST /api/app/trial`: one short free trial per device. The device id is never stored: only its keyed hash
//!   (HMAC-SHA256 with this panel's own key) under a UNIQUE constraint, claimed in the same transaction that makes the
//!   account, so a second claim (or two at once) gets 409 `already_claimed`.
//! - `POST /api/app/orders`: a TON order (Tonkeeper) priced here, with its own memo and exact nanoTON, and the
//!   cached rates it was priced at (`amount_toman`, `usd_amount`, `usd_toman_rate`, `ton_usd_rate`).
//! - `POST /api/app/orders/{id}/status {device_id}`: read-only, and only for the device that made the order (3.85);
//!   nothing a client sends can mark an order paid. The account's code is shown for a day after the delivery.
//! - `POST /api/app/toman-intent`: a single-use token (30 minutes) the bot turns into the manual toman payment of that
//!   exact plan (`t.me/<bot>?start=pay_<token>`): no code and no price ever goes into the link.
//! - `POST /api/app/toman-intent/status {token, device_id}`: read-only (3.84): where that handover is (`pending`, `paid`
//!   with the account's code, `rejected`, `expired`), so the app sees the bot's approval by itself; no «back to the app»
//!   link, deep link or code in any URL. 3.84.1: answered only to the device that made the token (its keyed hash is
//!   kept with it): the token alone, seen in a Telegram link, gets nothing.
//!
//! The watcher (`run`) settles an app order only from the chain: a finalized, not bounced payment into the order's own
//! wallet, at least its nanoTON, with exactly its memo, within its price's 2 hours, whose hash never paid anything
//! before (`pay_tx`, shared with the bot, and the UNIQUE `app_orders.tx_hash`); the order flips from `pending` to `paid`
//! and the account is made or renewed in one transaction.

use crate::db::User;
use crate::pay::TonIn;
use crate::util::now;
use crate::App;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::HashMap;
use std::sync::Arc;

type St = State<Arc<App>>;

/// The brand in the app and the bot
pub const BRAND: &str = "KANKI VPN";
pub const BRAND_FA: &str = "کانکی وی‌پی‌ان";
/// The panel's own key for device hashes (settings; made once)
const DEVICE_KEY: &str = "app_device_key";
/// An app's request body is small: the largest is an order (a few short fields)
const BODY_MAX: usize = 4096;
/// A toman handover token lives 30 minutes; a TON order's price 2 hours; the watcher looks back 3 hours
const INTENT_TTL: i64 = 1800;
const PRICE_TTL: i64 = 7200;
const WATCH_BACK: i64 = 3 * 3600;
/// How long the bot keeps a purchase started from a handover without its receipt (the bot's `PEND_TTL`)
const INTENT_PEND: i64 = 86400;

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/api/app/catalog", get(catalog))
        .route("/api/app/trial", post(trial))
        .route("/api/app/orders", post(order_create))
        .route("/api/app/quote", post(quote))
        .route("/api/app/offer", post(offer))
        .route("/api/app/orders/:id/status", post(order_status))
        .route("/api/app/toman-intent", post(toman_intent))
        .route("/api/app/toman-intent/status", post(intent_status))
        .layer(DefaultBodyLimit::max(BODY_MAX))
}

fn fail(st: StatusCode, code: &str) -> Response {
    (
        st,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "error": code })),
    )
        .into_response()
}

fn ok(v: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
}

/// A JSON body read strictly: the right content, the right fields and nothing else; 400 otherwise
fn body<T: for<'de> Deserialize<'de>>(raw: &axum::body::Bytes) -> Result<T, Response> {
    serde_json::from_slice(raw).map_err(|_| fail(StatusCode::BAD_REQUEST, "invalid_body"))
}

// ============================================================ catalog

/// One listed plan as the app shows it
#[derive(Clone, Debug, PartialEq)]
pub struct AppPlan {
    pub id: i64,
    pub name: String,
    pub days: i64,
    pub gb: f64,
    pub users: i64,
    pub toman: i64,
    pub badge: String,
}

/// The listed plans on sale (every one the whole service), cheapest first
pub fn listed_plans(app: &App) -> Vec<AppPlan> {
    app.db.with(|c| {
        let mut out = vec![];
        if let Ok(mut st) = c.prepare("SELECT id, COALESCE(name,''), COALESCE(days,0), COALESCE(gb,0), COALESCE(conns,1), COALESCE(toman,0), COALESCE(badge,'') FROM plans WHERE active=1 AND toman>0 AND COALESCE(service,'vip')='vip' AND COALESCE(category,'') NOT LIKE 'upgrade:%' ORDER BY toman, id") {
            if let Ok(it) = st.query_map([], |r| Ok(AppPlan { id: r.get(0)?, name: r.get(1)?, days: r.get(2)?, gb: r.get(3)?, users: r.get::<_, i64>(4)?.max(1), toman: r.get(5)?, badge: r.get(6)? })) {
                out.extend(it.flatten());
            }
        }
        out
    })
}

/// The plan an app may pay for: a listed VIP one (3.78: the Kanki app sells only VIP, its own plans), or a custom VIP
/// purchase at the price list's price (`make`: its plan row is made for an order; a quote only prices it, id 0)
fn plan_for(
    app: &App,
    plan_id: Option<i64>,
    gb: Option<i64>,
    days: Option<i64>,
    users: Option<i64>,
    make: bool,
) -> Result<AppPlan, Response> {
    let id = match (plan_id, gb, days) {
        (Some(id), None, None) => id,
        (None, Some(g), Some(d)) if !make => {
            let users = users.unwrap_or(1);
            let (name, _, toman) = crate::shop::custom_quote(&app.db, "vip", g, d, users)
                .map_err(|_| fail(StatusCode::BAD_REQUEST, "plan_not_offered"))?;
            return Ok(AppPlan {
                id: 0,
                name,
                days: d,
                gb: g as f64,
                users,
                toman,
                badge: String::new(),
            });
        }
        (None, Some(g), Some(d)) => {
            crate::shop::custom_plan(&app.db, "vip", g, d, users.unwrap_or(1))
                .map_err(|_| fail(StatusCode::BAD_REQUEST, "plan_not_offered"))?
        }
        _ => return Err(fail(StatusCode::BAD_REQUEST, "plan_required")),
    };
    let row: Option<(AppPlan, i64)> = app.db.with(|c| c.query_row(
        "SELECT id, COALESCE(name,''), COALESCE(days,0), COALESCE(gb,0), COALESCE(conns,1), COALESCE(toman,0), COALESCE(badge,''), COALESCE(active,1) FROM plans WHERE id=?1 AND COALESCE(category,'') NOT LIKE 'upgrade:%' AND COALESCE(service,'vip')='vip'",
        [id], |r| Ok((AppPlan { id: r.get(0)?, name: r.get(1)?, days: r.get(2)?, gb: r.get(3)?, users: r.get::<_, i64>(4)?.max(1), toman: r.get(5)?, badge: r.get(6)? }, r.get(7)?))).ok());
    match row {
        // a listed plan (active 1) or the custom purchase just made (active 2); never a retired one
        Some((p, a)) if (a == 1 || (a == 2 && plan_id.is_none())) && p.toman > 0 => Ok(p),
        _ => Err(fail(StatusCode::NOT_FOUND, "unknown_plan")),
    }
}

fn bot_username(app: &App) -> Option<String> {
    let n = app.db.get("bot_username");
    let n = n.trim();
    (n.len() >= 5 && n.len() <= 32 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| n.to_string())
}

fn ton_wallet(app: &App) -> Option<String> {
    if !app.db.on("ton_on") {
        return None;
    }
    crate::pay::raw_address(&app.db.get("ton_address"))
        .map(|_| app.db.get("ton_address").trim().to_string())
}

async fn catalog(State(app): St) -> Response {
    let bot = bot_username(&app);
    let plans: Vec<Value> = listed_plans(&app).into_iter().take(4).map(|p| json!({
        "id": p.id, "name": p.name, "gb": p.gb, "days": p.days, "users": p.users, "toman": p.toman, "badge": p.badge,
    })).collect();
    // the APK: the admin's own download link (the same check as everywhere it is shown), else the bot's «download the app» menu
    let apk = Some(crate::api::app_link(&app))
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| {
            bot.as_ref()
                .map(|b| format!("https://t.me/{}?start=app", b))
                .unwrap_or_default()
        });
    ok(json!({
        "brand": BRAND, "brand_fa": BRAND_FA, "bot_username": bot.clone().unwrap_or_default(),
        "ton_enabled": ton_wallet(&app).is_some(), "toman_enabled": bot.is_some() && app.db.on("card_on") && !app.db.get("card_number").trim().is_empty(),
        "plans": plans, "custom": crate::shop::custom_json(&app.db), "apk_url": apk,
        "trial": { "on": app.db.on("trial_on"), "quota_mb": trial_size(&app).0, "hours": trial_size(&app).1 },
    }))
}

// ============================================================ trial

/// The device id as the app sends it, checked and made canonical (trimmed, lower case): 16 to 256 characters of
/// letters, digits and `-_.:`; None otherwise
pub fn normalize_device(id: &str) -> Option<String> {
    let d = id.trim().to_ascii_lowercase();
    ((16..=256).contains(&d.len())
        && d.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c)))
    .then_some(d)
}

/// The panel's key for device hashes: made once (48 random characters, sealed at rest), never leaves the panel, kept
/// in memory after the first read. None when it cannot be read or saved (then no device is hashed: fail closed).
pub(crate) fn device_key(app: &App) -> Option<String> {
    app.db.kept(DEVICE_KEY, || {
        let k = app.db.get(DEVICE_KEY);
        if k.len() >= 32 {
            return Some(k);
        }
        match app.db.stored(DEVICE_KEY) {
            Ok(None) => {}
            Ok(Some(v)) if v.is_empty() => {}
            // a key is there but does not open (another master key), or the database cannot be read: a new key would
            // orphan every claimed trial
            Ok(Some(_)) | Err(_) => {
                eprintln!("app: the device key cannot be read");
                return None;
            }
        }
        let k = crate::util::rand_token(48);
        app.db.set(DEVICE_KEY, &k);
        (app.db.get(DEVICE_KEY) == k).then_some(k)
    })
}

/// HMAC-SHA256(panel key, normalized device id), hex: the only thing kept of a device
/// 3.84.1: the keyed hash that binds a toman handover to the device that made it (its own label, so it never equals the
/// trial's hash of the same device)
pub fn intent_device_hash(key: &str, normalized: &str) -> Option<String> {
    keyed(key, b"kanki-app-intent-v1:", normalized)
}

/// 3.85: the keyed hash that binds a TON order to the device that made it
pub fn order_device_hash(key: &str, normalized: &str) -> Option<String> {
    keyed(key, b"kanki-app-order-v1:", normalized)
}

fn keyed(key: &str, label: &[u8], normalized: &str) -> Option<String> {
    if key.len() < 32 {
        return None;
    }
    let mut m = Hmac::<Sha256>::new_from_slice(key.as_bytes()).ok()?;
    m.update(label);
    m.update(normalized.as_bytes());
    Some(hex::encode(m.finalize().into_bytes()))
}

pub fn device_hash(key: &str, normalized: &str) -> Option<String> {
    keyed(key, b"kanki-app-trial-v1:", normalized)
}

/// The app's VIP trial size: (MB, hours) — 3.82: its own settings, 2 GB for 48 hours by default
pub(crate) fn trial_size(app: &App) -> (i64, i64) {
    let n = |k: &str, d: i64, lo: i64, hi: i64| {
        app.db
            .get(k)
            .trim()
            .parse::<i64>()
            .unwrap_or(d)
            .clamp(lo, hi)
    };
    (
        n("app_trial_mb", 2048, 10, 10240),
        n("app_trial_hours", 48, 1, 720),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrialReq {
    device_id: String,
}

/// What a trial claim ended in
#[derive(Debug)]
pub enum Claim {
    Made(Box<User>),
    Taken,
}

/// The claim and the account in ONE transaction: the device's hash goes in first (UNIQUE), so a second claim of the
/// same device, at any time or at the same moment, makes nothing; a failed account leaves the device unclaimed
pub fn claim_trial(app: &App, hash: &str, ip: &str) -> Result<Claim, String> {
    let (mb, hours) = trial_size(app);
    let protos = app.db.service_protocols("vip");
    app.db.immediate(|c| {
        let n = c.execute("INSERT OR IGNORE INTO app_trials(device_hash, user_id, created, expires, ip) VALUES(?1, 0, ?2, ?3, ?4)",
            rusqlite::params![hash, now(), now() + hours * 3600, ip]).map_err(|e| e.to_string())?;
        if n != 1 {
            return Ok(Claim::Taken);
        }
        let u = crate::db::txn::create_user(c, "auto-test", mb as f64 / 1024.0, 1, 1, &protos, "", "trial", 0)?;
        let exp = now() + hours * 3600;
        c.execute("UPDATE users SET expires_at=?1, tier='vip' WHERE id=?2", rusqlite::params![exp, u.id]).map_err(|e| e.to_string())?;
        c.execute("UPDATE app_trials SET user_id=?1, expires=?2 WHERE device_hash=?3", rusqlite::params![u.id, exp, hash]).map_err(|e| e.to_string())?;
        crate::db::txn::user(c, u.id).map(|u| Claim::Made(Box::new(u))).ok_or_else(|| "the new trial is gone".to_string())
    })
}

async fn trial(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Response {
    let req: TrialReq = match body(&raw) {
        Ok(r) => r,
        Err(r) => return r,
    };
    let Some(dev) = normalize_device(&req.device_id) else {
        return fail(StatusCode::BAD_REQUEST, "invalid_device_id");
    };
    if !app.db.on("trial_on") {
        return fail(StatusCode::FORBIDDEN, "trial_off");
    }
    let Some(hash) = device_key(&app).and_then(|k| device_hash(&k, &dev)) else {
        return fail(StatusCode::INTERNAL_SERVER_ERROR, "server_error");
    };
    let ip = crate::util::client_ip(&h);
    match claim_trial(&app, &hash, &ip) {
        Ok(Claim::Made(u)) => {
            let a = app.clone();
            tokio::spawn(async move { crate::sync::sync_all(&a).await });
            ok(
                json!({ "activation_code": u.sub_code(), "expires_at": u.expires_at, "quota_mb": (u.limit_gb * 1024.0).round() as i64 }),
            )
        }
        Ok(Claim::Taken) => fail(StatusCode::CONFLICT, "already_claimed"),
        Err(e) => {
            eprintln!("app trial: not made: {}", e);
            fail(StatusCode::INTERNAL_SERVER_ERROR, "server_error")
        }
    }
}

// ============================================================ TON orders

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrderReq {
    #[serde(default)]
    activation_code: Option<String>,
    /// 3.82.3: the device whose app trial may carry the first-purchase offer (`device_offer`)
    #[serde(default)]
    device_id: Option<String>,
    #[serde(default)]
    new_account: Option<bool>,
    #[serde(default)]
    plan_id: Option<i64>,
    #[serde(default)]
    gb: Option<i64>,
    #[serde(default)]
    days: Option<i64>,
    #[serde(default)]
    users: Option<i64>,
    #[serde(default)]
    discount_code: Option<String>,
}

/// The account of an activation code (`kanki-<id>-<digits>`, or the digits alone); None when it names none
fn account_of(app: &App, code: &str) -> Option<User> {
    let code = code.trim();
    if code.len() > 80 {
        return None;
    }
    if code.contains('-') {
        crate::api::parse_code(code).and_then(|(id, c)| app.db.user_by_code(id, &c))
    } else {
        app.db.user_by_bare_code(code)
    }
}

/// A discount code's percent while it can still be used (1 to 90); None otherwise
fn discount_pct(app: &App, code: &str) -> Option<i64> {
    let code = code.trim();
    if code.is_empty()
        || code.len() > 32
        || !code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    app.db.with(|c| c.query_row("SELECT percent FROM discounts WHERE code=?1 AND uses_left>0 AND (COALESCE(expires,0)=0 OR expires>?2)",
        rusqlite::params![code, now()], |r| r.get::<_, i64>(0)).ok()).filter(|p| (1..=90).contains(p))
}

/// 3.82.3: the first-purchase offer of a device that took the app's free trial: (percent, until) while it lasts —
/// from the claim to `app_offer_hours` (24) after the trial's end — at `app_offer_pct` (15, 0 = off, at most 50).
/// The device is known only by its keyed hash (`app_trials`), never by what the app says about itself: an id that
/// never claimed a trial gets nothing. None otherwise.
/// 3.85: the offer is spent by the purchase that used it (delivered), so it is one purchase, not a window.
pub fn device_offer(app: &App, device_id: Option<&str>) -> Option<(i64, i64)> {
    device_offer_of(app, device_id).map(|(p, u, _)| (p, u))
}

/// `device_offer` with the trial's device hash (what a purchase that uses the offer spends on delivery)
fn device_offer_of(app: &App, device_id: Option<&str>) -> Option<(i64, i64, String)> {
    let pct = app
        .db
        .get("app_offer_pct")
        .trim()
        .parse::<i64>()
        .unwrap_or(15)
        .clamp(0, 50);
    if pct == 0 {
        return None;
    }
    let dev = normalize_device(device_id?)?;
    let hash = device_hash(&device_key(app)?, &dev)?;
    let ends: i64 = app.db.with(|c| {
        c.query_row(
            "SELECT expires FROM app_trials WHERE device_hash=?1 AND offer_used=0",
            [&hash],
            |r| r.get(0),
        )
        .ok()
    })?;
    let hours = app
        .db
        .get("app_offer_hours")
        .trim()
        .parse::<i64>()
        .unwrap_or(24)
        .clamp(1, 168);
    let until = ends.saturating_add(hours * 3600);
    (now() < until).then_some((pct, until, hash))
}

/// The percent a purchase gets and the discount code to spend: the better of the device's offer and a still-usable
/// code (never both); the code is spent only when it is the one used. Err = the code typed is not usable.
/// The third value is the trial's device hash when the device's offer is the one used (spent on delivery), else "".
fn best_discount(
    app: &App,
    code: Option<&str>,
    device_id: Option<&str>,
) -> Result<(i64, String, String), Response> {
    let (offer, offer_dev) = device_offer_of(app, device_id)
        .map(|x| (x.0, x.2))
        .unwrap_or((0, String::new()));
    let (c, cp) = match code.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => match discount_pct(app, c) {
            Some(p) => (c.to_string(), p),
            None => return Err(fail(StatusCode::BAD_REQUEST, "invalid_discount_code")),
        },
        None => (String::new(), 0),
    };
    Ok(if cp > offer {
        (cp, c, String::new())
    } else if offer > 0 {
        (offer, String::new(), offer_dev)
    } else {
        (0, String::new(), String::new())
    })
}

/// 3.82.3: `POST /api/app/offer {device_id}` — the device's first-purchase offer for the app's robot and store: its
/// percent, when it ends, and every listed plan's price with it (priced here, exactly as an order of it will be).
/// `{"pct":0}` when the device has none. Read-only.
async fn offer(State(app): St, raw: axum::body::Bytes) -> Response {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct OfferReq {
        device_id: String,
    }
    let req: OfferReq = match body(&raw) {
        Ok(r) => r,
        Err(r) => return r,
    };
    if normalize_device(&req.device_id).is_none() {
        return fail(StatusCode::BAD_REQUEST, "invalid_device_id");
    }
    match device_offer(&app, Some(&req.device_id)).filter(|_| app.db.on("sales_on")) {
        Some((pct, until)) => {
            let plans: Vec<Value> = listed_plans(&app).iter().map(|p| json!({ "id": p.id, "toman": p.toman, "offer_toman": discounted(p.toman, pct) })).collect();
            ok(json!({ "pct": pct, "until": until, "plans": plans }))
        }
        None => ok(json!({ "pct": 0 })),
    }
}

/// The price after a discount, never under 1,000 toman
pub fn discounted(toman: i64, pct: i64) -> i64 {
    ((toman as f64) * (100 - pct.clamp(0, 90)) as f64 / 100.0)
        .round()
        .max(1000.0) as i64
}

/// The comment an app order is paid with: KANKI-APP-<10 random>, never the shape of a bot order's
fn new_memo() -> String {
    format!("KANKI-APP-{}", crate::util::rand_token(10).to_uppercase())
}

async fn order_create(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Response {
    let req: OrderReq = match body(&raw) {
        Ok(r) => r,
        Err(r) => return r,
    };
    // 3.85: the order is the device's own: only it reads the status (and the account's code)
    let Some(dev) = req
        .device_id
        .as_deref()
        .and_then(normalize_device)
        .and_then(|d| order_device_hash(&device_key(&app)?, &d))
    else {
        return fail(StatusCode::BAD_REQUEST, "invalid_device_id");
    };
    let target = match (
        req.activation_code
            .as_deref()
            .filter(|c| !c.trim().is_empty()),
        req.new_account,
    ) {
        (Some(code), None | Some(false)) => match account_of(&app, code) {
            Some(u) => u.id,
            None => return fail(StatusCode::NOT_FOUND, "unknown_activation_code"),
        },
        (None, Some(true)) => 0,
        _ => return fail(StatusCode::BAD_REQUEST, "activation_code_or_new_account"),
    };
    if !app.db.on("sales_on") {
        return fail(StatusCode::FORBIDDEN, "sales_closed");
    }
    let Some(wallet) = ton_wallet(&app) else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "ton_unavailable");
    };
    let Some(wallet_raw) = crate::pay::raw_address(&wallet) else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "ton_unavailable");
    };
    let p = match plan_for(&app, req.plan_id, req.gb, req.days, req.users, true) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let (pct, discount, offer_dev) =
        match best_discount(&app, req.discount_code.as_deref(), req.device_id.as_deref()) {
            Ok(x) => x,
            Err(r) => return r,
        };
    let toman = discounted(p.toman, pct);
    let Some(rates) = crate::pay::rates(&app).await else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "rate_unavailable");
    };
    let Some(nano) = crate::pay::ton_nano(toman, &rates) else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "rate_unavailable");
    };
    let public_id = crate::util::rand_token(24);
    let memo = new_memo();
    let ip = crate::util::client_ip(&h);
    // the discount code's use is held by this order from now (given back when it is dropped unpaid): two orders at
    // once can never both use its last use
    let made = app.db.immediate(|c| {
        if !discount.is_empty() {
            let n = c.execute("UPDATE discounts SET uses_left=uses_left-1 WHERE code=?1 AND uses_left>0 AND (COALESCE(expires,0)=0 OR expires>?2)",
                rusqlite::params![discount, now()]).map_err(|e| e.to_string())?;
            if n != 1 {
                return Ok(false);
            }
        }
        c.execute(
            "INSERT INTO app_orders(public_id, plan_id, target, discount, toman, ton_nano, memo, wallet, status, created, ip, dev, offer_dev) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'pending',?9,?10,?11,?12)",
            rusqlite::params![public_id, p.id, target, discount, toman, nano.to_string(), memo, wallet_raw, now(), ip, dev, offer_dev]).map_err(|e| e.to_string())?;
        Ok(true)
    });
    match made {
        Ok(true) => {}
        Ok(false) => return fail(StatusCode::BAD_REQUEST, "invalid_discount_code"),
        Err(e) => {
            eprintln!("app order: not saved: {}", e);
            return fail(StatusCode::INTERNAL_SERVER_ERROR, "server_error");
        }
    }
    ok(json!({
        "order_id": public_id, "ton_amount": crate::pay::ton_text(nano), "ton_nano": nano.to_string(), "wallet_address": wallet,
        "memo": memo, "tonkeeper_uri": format!("ton://transfer/{}?amount={}&text={}", wallet, nano, memo),
        "toman": toman, "expires_at": now() + PRICE_TTL,
        "amount_toman": toman, "usd_amount": round_to(toman as f64 / rates.usd_toman, 2),
        "usd_toman_rate": rates.usd_toman.round() as i64, "ton_usd_rate": round_to(rates.ton_usd, 3),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QuoteReq {
    #[serde(default)]
    device_id: Option<String>,
    #[serde(default)]
    plan_id: Option<i64>,
    #[serde(default)]
    gb: Option<i64>,
    #[serde(default)]
    days: Option<i64>,
    #[serde(default)]
    users: Option<i64>,
    #[serde(default)]
    discount_code: Option<String>,
}

/// 3.82: `POST /api/app/quote` — what a plan costs right now, before the customer picks how to pay: the toman price
/// (after a still-usable discount code), today's rates and the TON amount, computed exactly as `order_create` does
/// (the same cached `pay::rates`, the same `discounted` and `ton_nano`). READ-ONLY: no order is made, no discount use
/// is spent, no memo or wallet is handed out, and (3.85) a custom size is priced in memory (no plan row is written);
/// the order still prices itself again when it is made.
async fn quote(State(app): St, raw: axum::body::Bytes) -> Response {
    let req: QuoteReq = match body(&raw) {
        Ok(r) => r,
        Err(r) => return r,
    };
    if !app.db.on("sales_on") {
        return fail(StatusCode::FORBIDDEN, "sales_closed");
    }
    let p = match plan_for(&app, req.plan_id, req.gb, req.days, req.users, false) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let (pct, _, _) =
        match best_discount(&app, req.discount_code.as_deref(), req.device_id.as_deref()) {
            Ok(x) => x,
            Err(r) => return r,
        };
    let toman = discounted(p.toman, pct);
    let Some(rates) = crate::pay::rates(&app).await else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "rate_unavailable");
    };
    let Some(nano) = crate::pay::ton_nano(toman, &rates) else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "rate_unavailable");
    };
    ok(json!({
        "plan_id": p.id, "amount_toman": toman, "discount_pct": pct,
        "usd_amount": round_to(toman as f64 / rates.usd_toman, 2),
        "usd_toman_rate": rates.usd_toman.round() as i64, "ton_usd_rate": round_to(rates.ton_usd, 3),
        "ton_amount": crate::pay::ton_text(nano), "ton_enabled": ton_wallet(&app).is_some(),
    }))
}

/// `x` rounded to `places` decimals (for showing the rates an order was priced at; the nanoTON uses the exact ones)
fn round_to(x: f64, places: i32) -> f64 {
    let f = 10f64.powi(places);
    (x * f).round() / f
}

/// An app order as the watcher and the status read it
#[derive(Clone, Debug, PartialEq)]
pub struct AppOrder {
    pub id: i64,
    pub plan_id: i64,
    pub target: i64,
    pub discount: String,
    pub ton_nano: u128,
    pub memo: String,
    /// the wallet it must be paid into (raw "0:HEX")
    pub wallet: String,
    pub created: i64,
    /// the trial device whose first-purchase offer this order used ("" = none): spent when it is paid
    pub offer_dev: String,
}

/// The payment of `o` among `txs` (what toncenter reported for its wallet, already only finalized, kept, not bounced:
/// `pay::incoming`), or None. Every rule must hold: the order's own wallet, at least its nanoTON, exactly its memo,
/// made within its price's 2 hours (not before the order), and a hash that never paid anything (`used`).
pub fn match_payment<'a>(
    o: &AppOrder,
    txs: &'a [TonIn],
    used: &dyn Fn(&str) -> bool,
) -> Option<&'a TonIn> {
    txs.iter().find(|t| {
        !t.hash.is_empty()
            && t.account.eq_ignore_ascii_case(&o.wallet)
            && t.nano >= o.ton_nano
            && crate::pay::same_memo(&t.comment, &o.memo)
            && t.at >= o.created - 120
            && t.at <= o.created + PRICE_TTL
            && !used(&t.hash)
    })
}

fn pending_orders(app: &App) -> Vec<AppOrder> {
    app.db.with(|c| {
        let mut out = vec![];
        if let Ok(mut st) = c.prepare("SELECT id, plan_id, target, discount, ton_nano, memo, wallet, created, offer_dev FROM app_orders WHERE status='pending' AND created>?1") {
            if let Ok(it) = st.query_map([now() - WATCH_BACK], |r| {
                let nano: String = r.get(4)?;
                Ok(AppOrder { id: r.get(0)?, plan_id: r.get(1)?, target: r.get(2)?, discount: r.get(3)?, ton_nano: nano.parse().unwrap_or(u128::MAX), memo: r.get(5)?, wallet: r.get(6)?, created: r.get(7)?, offer_dev: r.get(8)? })
            }) {
                out.extend(it.flatten());
            }
        }
        out
    })
}

fn tx_used(app: &App, hash: &str) -> bool {
    let (key, old) = crate::pay::tx_forms(hash);
    // a read error counts as used
    app.db.with(|c| c.query_row("SELECT (SELECT COUNT(*) FROM pay_tx WHERE id IN (?1,?2)) + (SELECT COUNT(*) FROM app_orders WHERE tx_hash IN (?1,?2))",
        [key, old], |r| r.get::<_, i64>(0)).unwrap_or(1)) > 0
}

fn union_list(a: &str, b: &str) -> String {
    let mut v: Vec<&str> = a
        .split(',')
        .map(|x| x.trim())
        .filter(|x| !x.is_empty())
        .collect();
    for x in b.split(',').map(|x| x.trim()).filter(|x| !x.is_empty()) {
        if !v.contains(&x) {
            v.push(x);
        }
    }
    v.join(",")
}

/// Settles one app order with its payment, all in ONE transaction: the order flips pending → paid (only one call
/// can), the hash is taken (never twice: `pay_tx` and the UNIQUE `tx_hash`), the discount use is spent, the account is
/// made (a new one) or renewed (the activation code's). Ok(Some(user)) = delivered now; Ok(None) = already settled or
/// the payment already used (nothing changed); Err = rolled back.
pub fn settle(app: &App, o: &AppOrder, tx: &TonIn) -> Result<Option<User>, String> {
    let vip = app.db.service_protocols("vip");
    let e = |x: rusqlite::Error| x.to_string();
    let res = app.db.immediate(|c| {
        let p: (f64, i64, i64) = c.query_row("SELECT COALESCE(gb,0), COALESCE(days,0), COALESCE(conns,1) FROM plans WHERE id=?1", [o.plan_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|_| "the order's plan is gone".to_string())?;
        let n = c.execute("UPDATE app_orders SET status='paid', tx_hash=?1, paid_at=?2, reveal_until=?3 WHERE id=?4 AND status='pending'",
            rusqlite::params![tx.hash, now(), now() + REVEAL_TTL, o.id]).map_err(|x| {
            if x.to_string().contains("UNIQUE") { "payment already used".to_string() } else { x.to_string() }
        })?;
        if n != 1 {
            return Ok(None);
        }
        // the shared ledger of every payment (bot and app): a hash pays one order, ever
        if !crate::db::txn::use_payment(c, &tx.hash, "ton", -o.id)? {
            return Err("payment already used".into());
        }
        // the discount code's use was taken when the order was made; the trial's offer is spent now
        if !o.offer_dev.is_empty() {
            c.execute("UPDATE app_trials SET offer_used=1 WHERE device_hash=?1", [&o.offer_dev]).map_err(e)?;
        }
        let uid = if o.target > 0 {
            let u = crate::db::txn::user(c, o.target).ok_or("the account to renew is gone")?;
            crate::db::txn::renew_plan(c, u.id, p.1, p.0)?;
            c.execute("UPDATE users SET max_conn=?1 WHERE id=?2 AND max_conn>0 AND max_conn<?1", rusqlite::params![p.2, u.id]).map_err(e)?;
            crate::db::txn::promote_trial(c, u.id)?;
            c.execute("UPDATE users SET tier='vip', protocols=?1, enabled=1 WHERE id=?2", rusqlite::params![union_list(&u.protocols, &vip), u.id]).map_err(e)?;
            u.id
        } else {
            let u = crate::db::txn::create_user(c, "auto", p.0, p.1, p.2, &vip, "", &format!("app order #{}", o.id), 0)?;
            c.execute("UPDATE users SET tier='vip' WHERE id=?1", [u.id]).map_err(e)?;
            u.id
        };
        c.execute("UPDATE app_orders SET user_id=?1 WHERE id=?2", rusqlite::params![uid, o.id]).map_err(e)?;
        crate::db::txn::user(c, uid).map(Some).ok_or_else(|| "not found".to_string())
    });
    match res {
        Err(x) if x == "payment already used" => Ok(None),
        r => r,
    }
}

/// Every 20 seconds while an app order waits: one read of each wallet settles all of them; finished trials go too
pub async fn run(app: Arc<App>) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        if crate::migrate::frozen() {
            continue;
        }
        sweep(&app, now());
        // the app's own trials (no Telegram owner); the bot removes the others and tells their owners
        let gone: Vec<User> = app
            .db
            .finished_trials()
            .into_iter()
            .filter(|u| u.tg_id == 0)
            .collect();
        for u in &gone {
            if let Err(e) = crate::api::delete_user(&app, u.id) {
                eprintln!("app: finished trial {} not removed: {}", u.id, e);
            }
        }
        let orders = pending_orders(&app);
        let mut by_wallet: HashMap<String, Vec<AppOrder>> = HashMap::new();
        for o in orders {
            by_wallet.entry(o.wallet.clone()).or_default().push(o);
        }
        let mut changed = !gone.is_empty();
        for (wallet, list) in by_wallet {
            let Some(since) = list.iter().map(|o| o.created).min() else {
                continue;
            };
            let txs = match crate::pay::recent(&app, &wallet, since - 120).await {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("app orders: the wallet could not be read: {}", e);
                    continue;
                }
            };
            for o in list {
                let Some(tx) = match_payment(&o, &txs, &|h| tx_used(&app, h)) else {
                    continue;
                };
                match settle(&app, &o, tx) {
                    Ok(Some(_)) => changed = true,
                    Ok(None) => {}
                    Err(e) => eprintln!("app order {}: not settled: {}", o.id, e),
                }
            }
        }
        if changed {
            crate::sync::sync_all(&app).await;
        }
    }
}

/// How long an unpaid TON purchase is kept: the TON watcher looks 3 hours back
pub const UNPAID_TTL: i64 = 6 * 3600;
/// How long the account's code is shown to the device after a delivery
const REVEAL_TTL: i64 = 86400;

/// 3.77.1: purchases the customer opened and never paid go by themselves (they never reach the admin's «open orders»):
/// 3.85: bot orders still `waiting` as long as their way of paying may still be paid (the bot's own expiry: NOWPayments
/// 48 hours, ZarinPal and Stars a day, TON `UNPAID_TTL`), app TON orders still `pending` after `UNPAID_TTL` (the
/// discount use each held goes back), toman handover tokens a day past their time (the app reads their status
/// meanwhile). An order with a receipt or a payment to check (`pending` in the bot) is never touched.
pub fn sweep(app: &App, t: i64) -> usize {
    let cut = t - UNPAID_TTL;
    let r = app.db.immediate(|c| -> Result<usize, String> {
        let e = |x: rusqlite::Error| x.to_string();
        let mut n = c.execute(
            "DELETE FROM orders WHERE status='waiting' AND ((method='ton' AND COALESCE(created,0)<?1) OR (method='np' AND COALESCE(created,0)<?2)
                 OR (method NOT IN ('ton','np') AND COALESCE(created,0)<?3))",
            rusqlite::params![cut, t - 2 * 86400, t - 86400]).map_err(e)?;
        let held: Vec<String> = {
            let mut st = c.prepare("SELECT discount FROM app_orders WHERE status='pending' AND created<?1 AND discount<>''").map_err(e)?;
            let v = st.query_map([cut], |r| r.get(0)).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
            v
        };
        for code in held {
            c.execute("UPDATE discounts SET uses_left=uses_left+1 WHERE code=?1", [&code]).map_err(e)?;
        }
        n += c.execute("DELETE FROM app_orders WHERE status='pending' AND created<?1", [cut]).map_err(e)?;
        c.execute("DELETE FROM app_intents WHERE exp<?1", [t - 86400]).map_err(e)?;
        Ok(n)
    });
    match r {
        Ok(n) => n,
        Err(e) => {
            eprintln!("unpaid orders: not cleaned: {}", e);
            0
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrderStatusReq {
    device_id: String,
}

/// `POST /api/app/orders/{id}/status {device_id}`: the status a client reads, only on the device that made the order
/// (any other, or the id alone, gets 404 as if there were none); it never changes anything. A paid order shows the
/// account's code for a day after the delivery, never after the code was made again or the account removed.
async fn order_status(State(app): St, Path(id): Path<String>, raw: axum::body::Bytes) -> Response {
    let req: OrderStatusReq = match body(&raw) {
        Ok(r) => r,
        Err(r) => return r,
    };
    if id.len() != 24 || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return fail(StatusCode::NOT_FOUND, "unknown_order");
    }
    let Some(want) =
        normalize_device(&req.device_id).and_then(|d| order_device_hash(&device_key(&app)?, &d))
    else {
        return fail(StatusCode::NOT_FOUND, "unknown_order");
    };
    let row: Option<(String, i64, i64, i64, String, String, i64)> = app.db.with(|c| c.query_row(
        "SELECT status, created, user_id, target, ton_nano, dev, reveal_until FROM app_orders WHERE public_id=?1", [&id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))).ok());
    let Some((status, created, uid, target, nano, _, reveal)) =
        row.filter(|r| !r.5.is_empty() && crate::util::ct_eq(&r.5, &want))
    else {
        return fail(StatusCode::NOT_FOUND, "unknown_order");
    };
    let t = now();
    let status = if status == "pending" && t > created + PRICE_TTL {
        "expired".to_string()
    } else {
        status
    };
    let mut v =
        json!({ "order_id": id, "status": status, "ton_nano": nano, "renewal": target > 0 });
    if status == "paid" && reveal > t {
        if let Some(u) = app.db.user(uid) {
            v["activation_code"] = json!(u.sub_code());
            v["expires_at"] = json!(u.expires_at);
        }
    }
    ok(v)
}

// ============================================================ toman through the bot

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IntentReq {
    #[serde(default)]
    plan_id: Option<i64>,
    #[serde(default)]
    gb: Option<i64>,
    #[serde(default)]
    days: Option<i64>,
    #[serde(default)]
    users: Option<i64>,
    #[serde(default)]
    activation_code: Option<String>,
    #[serde(default)]
    device_id: Option<String>,
}

/// A handover token: 22 letters and digits (with «pay_» it fits Telegram's 64-character start parameter)
pub fn valid_intent_token(t: &str) -> bool {
    t.len() == 22 && t.chars().all(|c| c.is_ascii_alphanumeric())
}

async fn toman_intent(State(app): St, raw: axum::body::Bytes) -> Response {
    let req: IntentReq = match body(&raw) {
        Ok(r) => r,
        Err(r) => return r,
    };
    if !app.db.on("sales_on") {
        return fail(StatusCode::FORBIDDEN, "sales_closed");
    }
    // 3.84.1: the handover is bound to this device (only it may read the purchase's status and code)
    let Some(dev) = req
        .device_id
        .as_deref()
        .and_then(normalize_device)
        .and_then(|d| intent_device_hash(&device_key(&app)?, &d))
    else {
        return fail(StatusCode::BAD_REQUEST, "invalid_device_id");
    };
    let Some(bot) = bot_username(&app) else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "bot_unavailable");
    };
    let target = match req
        .activation_code
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
    {
        Some(code) => match account_of(&app, code) {
            Some(u) => u.id,
            None => return fail(StatusCode::NOT_FOUND, "unknown_activation_code"),
        },
        None => 0,
    };
    let p = match plan_for(&app, req.plan_id, req.gb, req.days, req.users, true) {
        Ok(p) => p,
        Err(r) => return r,
    };
    // 3.82.3: the device's offer goes with the token (the bot prices the receipt with it; spent on delivery)
    let (pct, offer_dev) = device_offer_of(&app, req.device_id.as_deref())
        .map(|x| (x.0, x.2))
        .unwrap_or((0, String::new()));
    let token = crate::util::rand_token(22);
    let made = app.db.with(|c| c.execute("INSERT INTO app_intents(token, plan_id, target, created, exp, pct, dev, offer_dev) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        rusqlite::params![token, p.id, target, now(), now() + INTENT_TTL, pct, dev, offer_dev]));
    if let Err(e) = made {
        eprintln!("toman intent: not saved: {}", e);
        return fail(StatusCode::INTERNAL_SERVER_ERROR, "server_error");
    }
    ok(
        json!({ "intent_token": token, "bot_deep_link": format!("https://t.me/{}?start=pay_{}", bot, token), "expires_at": now() + INTENT_TTL }),
    )
}

/// Takes a handover token once: (plan id, account to renew or 0, the app trial's offer percent) while it is unused and
/// fresh; None otherwise
/// What an unused, unexpired handover is for (plan, account, offer percent), without taking it: the bot checks the
/// toman payment can be made before the one-time link is spent
pub fn peek_intent(app: &App, token: &str) -> Option<(i64, i64, i64)> {
    if !valid_intent_token(token) {
        return None;
    }
    app.db.with(|c| {
        c.query_row(
            "SELECT plan_id, target, pct FROM app_intents WHERE token=?1 AND used=0 AND exp>?2",
            rusqlite::params![token, now()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)?.clamp(0, 50))),
        )
        .ok()
    })
}

pub fn take_intent(app: &App, token: &str) -> Option<(i64, i64, i64)> {
    if !valid_intent_token(token) {
        return None;
    }
    app.db.with(|c| c.query_row("UPDATE app_intents SET used=1 WHERE token=?1 AND used=0 AND exp>?2 RETURNING plan_id, target, pct",
        rusqlite::params![token, now()], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)?.clamp(0, 50)))).ok())
}

/// 3.84: the bot made order `oid` from this handover (the receipt arrived): the token now follows that order
pub fn intent_order(app: &App, token: &str, oid: i64) {
    if !valid_intent_token(token) {
        return;
    }
    if let Err(e) = app.db.with(|c| {
        c.execute(
            "UPDATE app_intents SET oid=?1 WHERE token=?2 AND used=1",
            rusqlite::params![oid, token],
        )
    }) {
        eprintln!("toman intent: order not linked: {}", e);
    }
}

/// 3.84: order `oid` from the app was delivered on account `uid` (a new purchase's account is known only now)
/// The app shows the account's code for a day from now, and the trial's offer the purchase used is spent.
pub fn intent_delivered(app: &App, oid: i64, uid: i64) {
    let r = app.db.immediate(|c| {
        c.execute("UPDATE app_trials SET offer_used=1 WHERE device_hash IN (SELECT offer_dev FROM app_intents WHERE oid=?1 AND offer_dev<>'')", [oid])
            .map_err(|e| e.to_string())?;
        c.execute("UPDATE app_intents SET uid=?1, reveal_until=?2 WHERE oid=?3", rusqlite::params![uid, now() + REVEAL_TTL, oid]).map_err(|e| e.to_string())
    });
    if let Err(e) = r {
        eprintln!("toman intent: account not saved: {}", e);
    }
}

/// Where a toman handover is: `expired` (never opened in the bot in time, or opened and no receipt came while the
/// bot kept the purchase), `pending` (in the bot, receipt sent or being checked), `paid` (delivered: the account,
/// shown only for a day after the delivery: 0 otherwise), `rejected` (the admin turned the receipt down, or it failed)
pub fn intent_state(app: &App, token: &str, t: i64) -> Option<(&'static str, bool, i64)> {
    if !valid_intent_token(token) {
        return None;
    }
    let row: Option<(i64, i64, i64, i64, i64, i64)> = app.db.with(|c| {
        c.query_row(
            "SELECT target, used, exp, oid, uid, reveal_until FROM app_intents WHERE token=?1",
            [token],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .ok()
    });
    let (target, used, exp, oid, uid, reveal) = row?;
    let renewal = target > 0;
    if oid == 0 {
        // taken in the bot (used) but no receipt: the bot drops a started purchase after a day
        let over = if used == 0 {
            exp <= t
        } else {
            t > exp.saturating_add(INTENT_PEND)
        };
        return Some((if over { "expired" } else { "pending" }, renewal, 0));
    }
    let status: String = app
        .db
        .with(|c| {
            c.query_row(
                "SELECT COALESCE(status,'') FROM orders WHERE id=?1",
                [oid],
                |r| r.get(0),
            )
            .ok()
        })
        .unwrap_or_default();
    Some(match status.as_str() {
        "done" => {
            let who = if uid > 0 { uid } else { target };
            if who <= 0 {
                ("pending", renewal, 0)
            } else {
                ("paid", renewal, if reveal > t { who } else { 0 })
            }
        }
        "rejected" | "failed" => ("rejected", renewal, 0),
        // removed (never paid) after the handover's time
        "" => ("expired", renewal, 0),
        _ => ("pending", renewal, 0),
    })
}

/// Is `device_id` the device this handover was made on? (a token made without one belongs to no device)
pub fn intent_device_ok(app: &App, token: &str, device_id: &str) -> bool {
    if !valid_intent_token(token) {
        return false;
    }
    let Some(want) =
        normalize_device(device_id).and_then(|d| intent_device_hash(&device_key(app)?, &d))
    else {
        return false;
    };
    let have: Option<String> = app.db.with(|c| {
        c.query_row("SELECT dev FROM app_intents WHERE token=?1", [token], |r| {
            r.get(0)
        })
        .ok()
    });
    have.is_some_and(|h| !h.is_empty() && crate::util::ct_eq(&h, &want))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IntentStatusReq {
    token: String,
    device_id: String,
}

/// POST /api/app/toman-intent/status {token, device_id}: read-only, and only for the device that made the token (any
/// other device, or a token alone, gets 404 as if it did not exist). A delivered purchase gives its account's code (as
/// `GET /api/app/orders/{id}/status` does for TON)
async fn intent_status(State(app): St, raw: axum::body::Bytes) -> Response {
    let req: IntentStatusReq = match body(&raw) {
        Ok(r) => r,
        Err(r) => return r,
    };
    if !intent_device_ok(&app, &req.token, &req.device_id) {
        return fail(StatusCode::NOT_FOUND, "unknown_intent");
    }
    let Some((status, renewal, uid)) = intent_state(&app, &req.token, now()) else {
        return fail(StatusCode::NOT_FOUND, "unknown_intent");
    };
    let mut v = json!({ "status": status, "renewal": renewal });
    if status == "paid" && uid > 0 {
        if let Some(u) = app.db.user(uid) {
            v["activation_code"] = json!(u.sub_code());
            v["expires_at"] = json!(u.expires_at);
        }
    }
    ok(v)
}

#[cfg(test)]
#[path = "appapi_tests.rs"]
mod tests;
