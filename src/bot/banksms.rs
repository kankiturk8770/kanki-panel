//! 3.85: automatic card-to-card. A toman card order shown to the customer holds a unique payable amount (the price
//! plus a small unused offset) for 20 minutes; the owner's phone (KankiSmsGate) forwards the bank's deposit SMS to
//! `POST /api/bank/sms-hook`, signed with its own secret (`BANK_WEBHOOK_SECRET`, never the bot's token). A deposit
//! of exactly that amount into the configured account marks the order `paid` and the bot delivers it the same way
//! as an admin's approval. Every SMS is kept once in `bank_sms` (its hash is the key): one SMS can never settle two
//! orders, a retried one answers 200 again, a replayed request (same nonce) is refused.
use crate::util::now;
use crate::App;
use axum::{
    extract::{DefaultBodyLimit, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use hmac::{Hmac, Mac};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;
use std::sync::Arc;

pub const HOOK_PATH: &str = "/api/bank/sms-hook";
/// A unique amount is held this long (seconds)
pub const RESERVE_TTL: i64 = 1200;
/// The offsets added to the price, in tomans: 100, 110, … 990
const OFFSET_MIN: i64 = 100;
const OFFSET_MAX: i64 = 990;
const OFFSET_STEP: i64 = 10;
/// One customer holds at most this many unexpired amounts (a tap flood cannot use up the offsets)
const PER_CUSTOMER: i64 = 3;
/// A signed request is good this many seconds either side of the panel's clock
const SKEW: i64 = 300;
/// Nonces are kept a while past the window (a request can be replayed only inside it, and then is refused)
const NONCE_KEEP: i64 = 2 * SKEW + 60;
/// The body is a handful of short fields
const BODY_MAX: usize = 2048;
/// The secret must be long enough not to be guessed (32+ characters)
const SECRET_MIN: usize = 32;
/// The account the deposits go to, when kanki.env sets none
pub const DEFAULT_ACCOUNT: &str = "0312572790298";

type HmacSha256 = Hmac<Sha256>;

// ============================================================ unique amounts

/// A card order to be shown with its unique amount
pub struct CardOrder<'a> {
    pub tg: i64,
    pub plan: i64,
    pub kind: &'a str,
    pub target: i64,
    /// the price in tomans (after any discount)
    pub toman: i64,
    pub discount: &'a str,
    pub src: &'a str,
}

/// A held amount: the order, what to pay (tomans) and until when
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reserved {
    pub oid: i64,
    pub payable_toman: i64,
    pub expires_at: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum NoSlot {
    /// this customer already holds `PER_CUSTOMER` amounts
    TooMany,
    /// every offset of this price is held right now
    Full,
}

/// The amounts (rials) no new order may take: a shown order until it expires; a receipt sent for one keeps its
/// amount a day (the admin may still approve it, and a late deposit must not settle someone else's order)
fn taken(c: &Connection, t: i64) -> Result<Vec<i64>, String> {
    let mut st = c.prepare(
        "SELECT payable_amount_irr FROM orders WHERE payable_amount_irr>0 AND method='card' AND \
         ((status='waiting' AND expires_at>?1) OR (status IN ('pending','paid') AND created>?2))",
    ).map_err(|e| e.to_string())?;
    let v = st.query_map(params![t, t - 86400], |r| r.get::<_, i64>(0)).map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<i64>>>().map_err(|e| e.to_string())?;
    Ok(v)
}

/// The free payable amounts (tomans) for a price
pub fn free_amounts(c: &Connection, toman: i64, t: i64) -> Result<Vec<i64>, String> {
    let held = taken(c, t)?;
    Ok((OFFSET_MIN..=OFFSET_MAX).step_by(OFFSET_STEP as usize)
        .map(|o| toman + o)
        .filter(|a| !held.contains(&(a * 10)))
        .collect())
}

/// Makes the card order with a unique amount. Run inside one `BEGIN IMMEDIATE` transaction (`Db::immediate`), so
/// two customers can never be handed the same amount. `pick(n)` chooses one of `n` free amounts (random in the bot).
pub fn reserve(c: &Connection, o: &CardOrder, t: i64, pick: impl FnOnce(usize) -> usize) -> Result<Result<Reserved, NoSlot>, String> {
    if o.toman <= 0 {
        return Err("no price".into());
    }
    let mine: i64 = c.query_row(
        "SELECT COUNT(*) FROM orders WHERE tg_id=?1 AND method='card' AND status='waiting' AND payable_amount_irr>0 AND expires_at>?2",
        params![o.tg, t], |r| r.get(0)).map_err(|e| e.to_string())?;
    if mine >= PER_CUSTOMER {
        return Ok(Err(NoSlot::TooMany));
    }
    let free = free_amounts(c, o.toman, t)?;
    if free.is_empty() {
        return Ok(Err(NoSlot::Full));
    }
    let payable = free[pick(free.len()).min(free.len() - 1)];
    let exp = t + RESERVE_TTL;
    c.execute(
        "INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created,src,payable_amount_irr,expires_at) \
         VALUES(?1,?2,?3,?4,'card',?5,'waiting','',?6,?7,?8,?9,?10)",
        params![o.tg, o.plan, o.kind, o.target, o.toman.to_string(), o.discount, t, o.src, payable * 10, exp],
    ).map_err(|e| e.to_string())?;
    Ok(Ok(Reserved { oid: c.last_insert_rowid(), payable_toman: payable, expires_at: exp }))
}

/// A held order that is still waiting and unexpired: (payable tomans, expires) — for showing it again
pub fn still_held(c: &Connection, oid: i64, tg: i64, t: i64) -> Option<Reserved> {
    c.query_row(
        "SELECT payable_amount_irr, expires_at FROM orders WHERE id=?1 AND tg_id=?2 AND method='card' AND status='waiting' AND payable_amount_irr>0 AND expires_at>?3",
        params![oid, tg, t], |r| Ok(Reserved { oid, payable_toman: r.get::<_, i64>(0)? / 10, expires_at: r.get(1)? }),
    ).optional().ok().flatten()
}

// ============================================================ the webhook

/// The webhook secret, when it is set and safe: 32+ characters and not any of the panel's other secrets
pub fn secret(app: &App) -> Option<Vec<u8>> {
    let s = app.env.get("BANK_WEBHOOK_SECRET").map(|s| s.trim().to_string()).unwrap_or_default();
    if s.len() < SECRET_MIN {
        return None;
    }
    for k in ["bot_token", "mon_token", "tgb_token", "tgb_pass", "kmix_secret", "sub_link_key"] {
        let other = app.db.get(k);
        if !other.is_empty() && crate::util::ct_eq(other.trim(), &s) {
            eprintln!("bank sms: BANK_WEBHOOK_SECRET is the same as another panel secret ({}); automatic card payments are off", k);
            return None;
        }
    }
    Some(s.into_bytes())
}

/// Is automatic card payment on (the secret is set)?
pub fn enabled(app: &App) -> bool {
    secret(app).is_some()
}

/// The account deposits must go to (kanki.env `BANK_ACCOUNT_NUMBER`, digits only)
pub fn account(app: &App) -> String {
    let a: String = app.env.get("BANK_ACCOUNT_NUMBER").map(|s| s.chars().filter(|c| c.is_ascii_digit()).collect()).unwrap_or_default();
    if a.is_empty() { DEFAULT_ACCOUNT.to_string() } else { a }
}

/// hex HMAC-SHA256 over `timestamp + "." + nonce + "." + body` (None only for a key HMAC refuses, which it never does);
/// the phone signs, the panel only verifies
#[cfg(test)]
pub fn sign(secret: &[u8], ts: &str, nonce: &str, body: &[u8]) -> Option<String> {
    mac(secret, ts, nonce, body).map(|m| hex::encode(m.finalize().into_bytes()))
}

fn mac(secret: &[u8], ts: &str, nonce: &str, body: &[u8]) -> Option<HmacSha256> {
    let mut m = <HmacSha256 as Mac>::new_from_slice(secret).ok()?;
    m.update(ts.as_bytes());
    m.update(b".");
    m.update(nonce.as_bytes());
    m.update(b".");
    m.update(body);
    Some(m)
}

/// Constant-time check of a hex signature
pub fn verify(secret: &[u8], ts: &str, nonce: &str, body: &[u8], sig_hex: &str) -> bool {
    let Ok(sig) = hex::decode(sig_hex.trim()) else { return false };
    sig.len() == 32 && mac(secret, ts, nonce, body).is_some_and(|m| m.verify_slice(&sig).is_ok())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hook {
    sender: String,
    account: String,
    amount_irr: i64,
    bank_date: String,
    bank_time: String,
    sms_hash: String,
}

/// What a valid deposit SMS did
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// order `oid` of customer `tg` is now `paid`
    Matched { oid: i64, tg: i64, amount_irr: i64, date: String, time: String },
    /// no single waiting order has this amount: kept for the admins
    Unmatched { amount_irr: i64, date: String, time: String },
    /// this SMS was already taken (a retry): nothing changes
    Duplicate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    NotConfigured,
    BadSignature,
    Stale,
    Replay,
    BadBody,
    WrongAccount,
    Db,
}

impl Refusal {
    fn status(self) -> (StatusCode, &'static str) {
        match self {
            Refusal::NotConfigured => (StatusCode::SERVICE_UNAVAILABLE, "not_configured"),
            Refusal::BadSignature => (StatusCode::UNAUTHORIZED, "invalid_signature"),
            Refusal::Stale => (StatusCode::UNAUTHORIZED, "stale_timestamp"),
            Refusal::Replay => (StatusCode::UNAUTHORIZED, "replayed_nonce"),
            Refusal::BadBody => (StatusCode::BAD_REQUEST, "invalid_body"),
            Refusal::WrongAccount => (StatusCode::UNPROCESSABLE_ENTITY, "wrong_account"),
            Refusal::Db => (StatusCode::SERVICE_UNAVAILABLE, "try_again"),
        }
    }
}

fn header<'a>(h: &'a HeaderMap, k: &str) -> &'a str {
    h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("")
}

fn short_text(s: &str, max: usize, ok: impl Fn(char) -> bool) -> bool {
    !s.is_empty() && s.chars().count() <= max && s.chars().all(ok)
}

fn hook_ok(h: &Hook) -> bool {
    short_text(&h.sender, 64, |c| !c.is_control())
        && short_text(&h.account, 26, |c| c.is_ascii_digit())
        && h.amount_irr > 0 && h.amount_irr <= 1_000_000_000_000
        && (h.bank_date.is_empty() || short_text(&h.bank_date, 16, |c| c.is_ascii_digit() || c == '/' || c == '-'))
        && (h.bank_time.is_empty() || short_text(&h.bank_time, 8, |c| c.is_ascii_digit() || c == ':'))
        && h.sms_hash.len() == 64 && h.sms_hash.chars().all(|c| c.is_ascii_hexdigit())
}

/// Checks one signed request and settles it in ONE transaction: the nonce is spent, the SMS is written once, and
/// the single waiting order of exactly that amount (unexpired) flips to `paid`.
pub fn process(app: &App, h: &HeaderMap, raw: &[u8], t: i64) -> Result<Outcome, Refusal> {
    let Some(secret) = secret(app) else { return Err(Refusal::NotConfigured) };
    let (ts, nonce, sig) = (header(h, "x-timestamp"), header(h, "x-nonce"), header(h, "x-signature"));
    if !short_text(ts, 12, |c| c.is_ascii_digit())
        || !short_text(nonce, 64, |c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        || nonce.len() < 16
        || !verify(&secret, ts, nonce, raw, sig)
    {
        return Err(Refusal::BadSignature);
    }
    let Ok(at) = ts.parse::<i64>() else { return Err(Refusal::BadSignature) };
    if (t - at).abs() > SKEW {
        return Err(Refusal::Stale);
    }
    let hook: Hook = serde_json::from_slice(raw).map_err(|_| Refusal::BadBody)?;
    if !hook_ok(&hook) {
        return Err(Refusal::BadBody);
    }
    if !crate::util::ct_eq(&hook.account, &account(app)) {
        return Err(Refusal::WrongAccount);
    }
    let hash = hook.sms_hash.to_ascii_lowercase();
    let r = app.db.immediate(|c| {
        let db = |e: rusqlite::Error| e.to_string();
        c.execute("DELETE FROM bank_nonces WHERE at<?1", [t - NONCE_KEEP]).map_err(db)?;
        if c.execute("INSERT OR IGNORE INTO bank_nonces(nonce, at) VALUES(?1, ?2)", params![nonce, t]).map_err(db)? != 1 {
            return Ok(Err(Refusal::Replay));
        }
        let seen: Option<i64> = c.query_row("SELECT oid FROM bank_sms WHERE sms_hash=?1", [&hash], |r| r.get(0)).optional().map_err(db)?;
        if seen.is_some() {
            return Ok(Ok(Outcome::Duplicate));
        }
        let hits: Vec<(i64, i64)> = {
            let mut st = c.prepare(
                "SELECT id, tg_id FROM orders WHERE method='card' AND payable_amount_irr=?1 AND status IN ('waiting','pending') AND expires_at>?2 LIMIT 2",
            ).map_err(db)?;
            let v = st.query_map(params![hook.amount_irr, t], |r| Ok((r.get(0)?, r.get(1)?))).map_err(db)?
                .collect::<rusqlite::Result<Vec<(i64, i64)>>>().map_err(db)?;
            v
        };
        let (date, time) = (hook.bank_date.clone(), hook.bank_time.clone());
        let matched = match hits.as_slice() {
            [(oid, tg)] => {
                let rf = format!("sms:{}", &hash[..16]);
                let n = c.execute("UPDATE orders SET status='paid', ref=?1, decided=?2 WHERE id=?3 AND status IN ('waiting','pending')",
                    params![rf, t, oid]).map_err(db)?;
                (n == 1).then_some((*oid, *tg))
            }
            _ => None,
        };
        c.execute(
            "INSERT INTO bank_sms(sms_hash, amount_irr, account, bank_date, bank_time, oid, status, at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![hash, hook.amount_irr, hook.account, date, time, matched.map(|m| m.0).unwrap_or(0),
                if matched.is_some() { "matched" } else { "unmatched" }, t],
        ).map_err(db)?;
        Ok(Ok(match matched {
            Some((oid, tg)) => Outcome::Matched { oid, tg, amount_irr: hook.amount_irr, date, time },
            None => Outcome::Unmatched { amount_irr: hook.amount_irr, date, time },
        }))
    });
    match r {
        Ok(x) => x,
        Err(e) => {
            eprintln!("bank sms: not saved: {}", e);
            Err(Refusal::Db)
        }
    }
}

pub fn router() -> Router<Arc<App>> {
    Router::new().route(HOOK_PATH, post(sms_hook)).layer(DefaultBodyLimit::max(BODY_MAX))
}

async fn sms_hook(State(app): State<Arc<App>>, h: HeaderMap, raw: axum::body::Bytes) -> Response {
    let out = match process(&app, &h, &raw, now()) {
        Ok(o) => o,
        Err(r) => {
            let (st, code) = r.status();
            return (st, [(header::CACHE_CONTROL, "no-store")], Json(json!({ "error": code }))).into_response();
        }
    };
    let status = match &out {
        Outcome::Matched { .. } => "matched",
        Outcome::Unmatched { .. } => "unmatched",
        Outcome::Duplicate => "duplicate",
    };
    if out != Outcome::Duplicate {
        // the delivery (making the account, Telegram messages) runs on its own; the phone gets its answer now.
        // Without a running bot the paid order is delivered by the bot's next round (`deliver_paid_cards`).
        match crate::bot::running() {
            Some(bot) => {
                tokio::spawn(async move { bot.bank_outcome(&out).await });
            }
            None => eprintln!("bank sms: {} deposit saved; the bot is not running, it is handled when it starts", status),
        }
    }
    ([(header::CACHE_CONTROL, "no-store")], Json(json!({ "status": status }))).into_response()
}

/// The signed headers of a request, as KankiSmsGate sends them (tests)
#[cfg(test)]
pub(crate) fn signed_headers(secret: &str, ts: i64, nonce: &str, body: &str) -> HeaderMap {
    let mut h = HeaderMap::new();
    let ts = ts.to_string();
    let sig = sign(secret.as_bytes(), &ts, nonce, body.as_bytes()).unwrap_or_default();
    for (k, v) in [("x-timestamp", ts.as_str()), ("x-nonce", nonce), ("x-signature", sig.as_str()), ("content-type", "application/json")] {
        if let Ok(v) = axum::http::HeaderValue::from_str(v) {
            h.insert(k, v);
        }
    }
    h
}

#[cfg(test)]
#[path = "banksms_tests.rs"]
mod tests;
