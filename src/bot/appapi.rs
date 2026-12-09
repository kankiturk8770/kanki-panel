//! 3.77: the Kanki Android app's own API (`/api/app/*`), open to the app without a panel login and limited per address
//! (`limit::public_path_limit`):
//!
//! - `GET  /api/app/catalog`: the brand, the bot, the four listed plans, the custom price list, the APK.
//! - `POST /api/app/trial`: one short free trial per device. The device id is never stored: only its keyed hash
//!   (HMAC-SHA256 with this panel's own key) under a UNIQUE constraint, claimed in the same transaction that makes the
//!   account, so a second claim (or two at once) gets 409 `already_claimed`.
//! - `POST /api/app/offer {device_id}`: the app trial's first-purchase offer (read-only).
//! - `POST /api/app/renew {activation_code, device_id?}` (3.89): a single-use token (30 minutes) the bot turns into the
//!   renewal of that account (`t.me/<bot>?start=rn_<token>`): the customer picks the plan and pays in the bot, with
//!   every way of paying the bot has. No code and no price ever goes into the link.
//!
//! 3.89: the app sells nothing by itself any more: its TON orders (`/api/app/orders`, `/quote`, `/orders/:id/status`)
//! and the toman handover (`/api/app/toman-intent`, `/status`) are gone; every purchase and renewal is made in the bot.
//! Old rows of `app_orders` stay (history, upgrade credit); the sweep still drops unpaid ones.

use crate::db::User;
use crate::util::now;
use crate::App;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Sha256;
use std::sync::Arc;

type St = State<Arc<App>>;

/// The brand in the app and the bot
pub const BRAND: &str = "KANKI VPN";
pub const BRAND_FA: &str = "کانکی وی‌پی‌ان";
/// The panel's own key for device hashes (settings; made once)
const DEVICE_KEY: &str = "app_device_key";
/// An app's request body is small: the largest is a renewal (a code and a device id)
const BODY_MAX: usize = 4096;
/// A renewal handover token lives 30 minutes
const INTENT_TTL: i64 = 1800;

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/api/app/catalog", get(catalog))
        .route("/api/app/trial", post(trial))
        .route("/api/app/offer", post(offer))
        .route("/api/app/renew", post(renew))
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
fn bot_username(app: &App) -> Option<String> {
    let n = app.db.get("bot_username");
    let n = n.trim();
    (n.len() >= 5 && n.len() <= 32 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| n.to_string())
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
        // 3.89: the app pays for nothing by itself: older apps read these two and hide their TON and toman buttons
        "ton_enabled": false, "toman_enabled": false,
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

fn keyed(key: &str, label: &[u8], normalized: &str) -> Option<String> {
    if key.len() < 32 {
        return None;
    }
    let mut m = Hmac::<Sha256>::new_from_slice(key.as_bytes()).ok()?;
    m.update(label);
    m.update(normalized.as_bytes());
    Some(hex::encode(m.finalize().into_bytes()))
}

/// HMAC-SHA256(panel key, normalized device id), hex: the only thing kept of a device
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

// ============================================================ the trial's offer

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

// ============================================================ renewal through the bot

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenewReq {
    activation_code: String,
    /// the device whose app trial may carry the first-purchase offer (`device_offer`)
    #[serde(default)]
    device_id: Option<String>,
}

/// A handover token: 22 letters and digits (with «rn_» it fits Telegram's 64-character start parameter)
pub fn valid_intent_token(t: &str) -> bool {
    t.len() == 22 && t.chars().all(|c| c.is_ascii_alphanumeric())
}

/// 3.89: `POST /api/app/renew {activation_code, device_id?}` — the bot link that renews this account: a single-use
/// token (30 minutes) bound to the account (and to the trial's offer of the device, when it has one). The plan, the
/// price and the way of paying are all chosen in the bot; nothing is bought here.
async fn renew(State(app): St, raw: axum::body::Bytes) -> Response {
    let req: RenewReq = match body(&raw) {
        Ok(r) => r,
        Err(r) => return r,
    };
    if req
        .device_id
        .as_deref()
        .is_some_and(|d| normalize_device(d).is_none())
    {
        return fail(StatusCode::BAD_REQUEST, "invalid_device_id");
    }
    if !app.db.on("sales_on") {
        return fail(StatusCode::FORBIDDEN, "sales_closed");
    }
    let Some(bot) = bot_username(&app) else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "bot_unavailable");
    };
    let Some(target) = account_of(&app, &req.activation_code) else {
        return fail(StatusCode::NOT_FOUND, "unknown_activation_code");
    };
    // the trial's offer goes with the token (the bot prices the renewal with it; spent on delivery)
    let (pct, offer_dev) = device_offer_of(&app, req.device_id.as_deref())
        .map(|x| (x.0, x.2))
        .unwrap_or((0, String::new()));
    let token = crate::util::rand_token(22);
    let exp = now() + INTENT_TTL;
    // plan 0: the plan is picked in the bot
    let made = app.db.with(|c| c.execute("INSERT INTO app_intents(token, plan_id, target, created, exp, pct, offer_dev) VALUES(?1,0,?2,?3,?4,?5,?6)",
        rusqlite::params![token, target.id, now(), exp, pct, offer_dev]));
    if let Err(e) = made {
        eprintln!("app renew: token not saved: {}", e);
        return fail(StatusCode::INTERNAL_SERVER_ERROR, "server_error");
    }
    ok(
        json!({ "bot_deep_link": format!("https://t.me/{}?start=rn_{}", bot, token), "expires_at": exp }),
    )
}

/// Takes a renewal token once: (account to renew, the app trial's offer percent) while it is unused and fresh; None
/// otherwise (unknown, used, expired, or an old plan handover)
pub fn take_renew(app: &App, token: &str) -> Option<(i64, i64)> {
    if !valid_intent_token(token) {
        return None;
    }
    let r = app.db.with(|c| c.query_row("UPDATE app_intents SET used=1 WHERE token=?1 AND used=0 AND exp>?2 AND plan_id=0 AND target>0 RETURNING target, pct",
        rusqlite::params![token, now()], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?.clamp(0, 50)))));
    match r {
        Ok(x) => Some(x),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(e) => {
            eprintln!("app renew: token not read: {}", e);
            None
        }
    }
}

/// The bot made order `oid` from this handover: the token now follows that order (its delivery spends the offer)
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
        eprintln!("app renew: order not linked: {}", e);
    }
}

/// Order `oid` from the app was delivered on account `uid`: the trial's offer the purchase used is spent
pub fn intent_delivered(app: &App, oid: i64, uid: i64) {
    let r = app.db.immediate(|c| {
        c.execute("UPDATE app_trials SET offer_used=1 WHERE device_hash IN (SELECT offer_dev FROM app_intents WHERE oid=?1 AND offer_dev<>'')", [oid])
            .map_err(|e| e.to_string())?;
        c.execute("UPDATE app_intents SET uid=?1 WHERE oid=?2", rusqlite::params![uid, oid]).map_err(|e| e.to_string())
    });
    if let Err(e) = r {
        eprintln!("app renew: delivery not saved: {}", e);
    }
}

// ============================================================ housekeeping

/// Every 20 seconds: unpaid purchases and finished app trials go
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
        if !gone.is_empty() {
            crate::sync::sync_all(&app).await;
        }
    }
}

/// How long an unpaid TON purchase is kept (the bot's TON check looks back 3 hours)
pub const UNPAID_TTL: i64 = 6 * 3600;

/// 3.77.1: purchases the customer opened and never paid go by themselves (they never reach the admin's «open orders»):
/// 3.85: bot orders still `waiting` as long as their way of paying may still be paid (the bot's own expiry: NOWPayments
/// 48 hours, ZarinPal and Stars a day, TON `UNPAID_TTL`), old app TON orders (before 3.89) still `pending`
/// after `UNPAID_TTL` (the discount use each held goes back), app handover tokens a day past their time. An order with a receipt or a payment to check (`pending` in the bot) is never touched.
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

#[cfg(test)]
#[path = "appapi_tests.rs"]
mod tests;
