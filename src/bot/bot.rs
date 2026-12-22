//! ربات تلگرام داخلی: فروش، پرداخت، سرویس‌ها، مدیریت کامل
use crate::api::origin;
use crate::db::User;
use crate::util::{cfg_name_from, ct_eq, esc, now, valid_cfg_name};
use crate::{sync, App};
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
enum Wait {
    /// the receipt of a payment by `method`, for exactly what the customer was told to pay
    Receipt(String, Box<Quoted>),
    Set(String),
    Plan,
    Search,
    Make,
    Extend(i64),
    Broadcast,
    BroadcastPin,
    DiscountAdd,
    DiscountUse,
    /// next message from the admin (video, file, photo or text) becomes a new tutorial
    GuideNew,
    GuideTitle(i64),
    GuideCap(i64),
    GuideFile(i64),
    /// (plan id, column)
    PlanField(i64, String),
    CatRename(String),
    /// a customer types the name of their config, then this continues ("trial" or "buy")
    CfgName(String),
    /// a TON order: the customer may send the transaction's link
    TonTx(i64),
    /// a customer renames one of their accounts
    Rename(i64),
    /// the admin types "days GB [reason]" of a gift: for one account, or 0 = every active account
    Gift(i64),
    /// the admin sends a premium emoji for a button (its key)
    Icon(String),
    /// the admin types the amount of a quick gift or discount (`quick::KINDS`)
    Camp(String),
    /// the admin sends the app's files one by one: 0 Android arm64, 1 Android armv7, 2 Windows
    AppFile(usize),
}

#[derive(Clone)]
struct Pending {
    plan: i64,
    kind: String,
    target: i64,
    discount: String,
    percent: i64,
    /// when it was last changed: an entry left for a day is dropped
    at: i64,
    /// 3.77: the purchase came from the Kanki app (3.89: `/start rn_<token>`, a renewal)
    app: bool,
    /// that handover's token: the order its receipt makes is linked to it (its delivery spends the trial's offer)
    intent: String,
}

/// A purchase as the customer was told to pay for it: a plan opened afterwards, a campaign that ended or a price that
/// changed meanwhile never changes what a receipt is for
#[derive(Clone)]
struct Quoted {
    pe: Pending,
    toman: i64,
    usd: f64,
    deal: crate::campaign::Deal,
    at: i64,
}

/// What a receipt is known by when it is sent again (empty = nothing to know it by)
#[derive(Default)]
struct Proof {
    /// the photo's own id at Telegram, or the transaction's id
    id: String,
    /// a photo's size in pixels and bytes: the same picture uploaded again has the same one
    look: String,
}

impl Proof {
    fn photo(m: &Value) -> Proof {
        let Some(p) = m["photo"].as_array().and_then(|a| a.last()) else {
            return Proof::default();
        };
        let id = p["file_unique_id"].as_str().unwrap_or("");
        let n = |k: &str| p[k].as_i64().unwrap_or(0);
        Proof {
            id: if id.is_empty() {
                String::new()
            } else {
                format!("photo:{}", id)
            },
            look: if n("file_size") > 0 {
                format!("{}x{}:{}", n("width"), n("height"), n("file_size"))
            } else {
                String::new()
            },
        }
    }

    fn tx(id: &str) -> Proof {
        // a link to an explorer ends with the same id; hex is written in both cases
        let id = id.trim().trim_end_matches('/');
        let id = id.rsplit(['/', '=']).next().unwrap_or(id);
        Proof {
            id: format!("tx:{}", id.to_lowercase()),
            look: String::new(),
        }
    }
}

/// A quote older than this is named to the admin with its receipt
const QUOTE_OLD: i64 = 3 * 3600;

impl Default for Pending {
    fn default() -> Self {
        Pending {
            plan: 0,
            kind: String::new(),
            target: 0,
            discount: String::new(),
            percent: 0,
            at: now(),
            app: false,
            intent: String::new(),
        }
    }
}

/// The app files an admin sends to the bot, in order: (type, what to send, file endings)
const APP_STEPS: &[(&str, &str, &[&str])] = &[
    (
        "arm64-v8a",
        "📱 اندروید <b>arm64</b> (گوشی‌های جدید، 64 بیتی) · فایل <code>.apk</code>",
        &["apk"],
    ),
    (
        "armeabi-v7a",
        "📱 اندروید <b>armv7</b> (گوشی‌های قدیمی، 32 بیتی) · فایل <code>.apk</code>",
        &["apk"],
    ),
    (
        "windows",
        "💻 <b>ویندوز</b> · فایل <code>.exe</code>، <code>.msi</code> یا <code>.zip</code>",
        &["exe", "msi", "zip"],
    ),
];

/// How long a started purchase (`pend`) is kept without any change
const PEND_TTL: i64 = 86400;
/// The text of every purchase button while sales are closed
#[path = "quick.rs"]
mod quick;

const SALES_CLOSED: &str = "⛔️ <b>فروش موقتاً بسته است</b>\n\n▫️ به‌زودی دوباره باز می‌شود.";

pub struct Bot {
    app: Arc<App>,
    token: String,
    admins: Vec<i64>,
    http: reqwest::Client,
    /// Telegram Bot API address (a local fake one in the tests)
    api: String,
    waits: Mutex<HashMap<i64, Wait>>,
    pend: Mutex<HashMap<i64, Pending>>,
    /// callback queries already answered: Telegram takes only the first answer of each
    /// (with when, so an id a panicked handler or a late answer left behind is dropped after `ANSWER_KEEP`)
    answered: Mutex<HashMap<String, i64>>,
    /// a gift for everyone waiting for the admin's "yes": admin -> (days, GB, reason)
    gifts: Mutex<HashMap<i64, (i64, f64, String)>>,
    /// the words an admin wrote under a quick gift, until «yes» (`quick.rs`)
    camp_notes: Mutex<HashMap<i64, String>>,
    /// each admin's copy of an order's receipt: order -> (chat, message, is a photo, text), so a decision
    /// shows on every copy (lost on restart: then only the copy that was tapped changes)
    order_msgs: Mutex<HashMap<i64, Vec<ReceiptCopy>>>,
    /// customers seen in the required channel, until when (asked again after 10 minutes)
    members: Mutex<HashMap<i64, i64>>,
    /// the bot's @username (asked from Telegram once)
    me_name: Mutex<String>,
    /// each chat's current menu message («screen»): the next menu replaces it, so a purchase reads as one page
    /// that changes step by step instead of a pile of old menus. Never a message that delivered something.
    screens: Mutex<HashMap<i64, i64>>,
}

/// One admin's copy of an order receipt: (chat, message, is a photo, text)
type ReceiptCopy = (i64, i64, bool, String);

type Kb = Vec<Vec<(String, String)>>;

/// `a` with the names of `b` it does not have yet added at the end (comma lists)
/// What one delivery needs, read before the database is locked (`Bot::fulfill`)
struct Deliver {
    oid: i64,
    tg: i64,
    kind: String,
    target: i64,
    discount: String,
    personal: bool,
    back: bool,
    name: String,
    nodes: String,
    protocols: String,
    vip_protocols: String,
    bonus_pct: f64,
    refs: RefCfg,
}

/// What a delivery did (for the messages sent after the commit)
struct Delivered {
    user: User,
    code_ok: bool,
    bonus_gb: f64,
    /// what a campaign added: (its name, GB, days)
    campaign: Option<(String, f64, i64)>,
    bank: Option<(f64, i64)>,
    referral: Option<RefOut>,
}

/// The referral settings
#[derive(Clone, Copy)]
struct RefCfg {
    pct: f64,
    gb: f64,
    days: i64,
}

impl RefCfg {
    fn read(db: &crate::db::Db) -> RefCfg {
        RefCfg {
            pct: db
                .get("ref_pct")
                .parse::<f64>()
                .unwrap_or(0.0)
                .clamp(0.0, 100.0),
            gb: db
                .get("ref_gb")
                .parse::<f64>()
                .unwrap_or(0.0)
                .clamp(0.0, 1000.0),
            days: db.get("ref_days").parse::<i64>().unwrap_or(0).clamp(0, 365),
        }
    }
}

/// An inviter's reward: who, how much, and the account it went to (None = kept in their bank)
struct RefOut {
    by: i64,
    first: bool,
    gb: f64,
    days: i64,
    account: Option<String>,
}

/// Why an order was not written, for the customer
const DEAL_GONE: &str =
    "⚠️ <b>این تخفیف دیگر باز نیست</b>\n\n👇 پلن را دوباره انتخاب کنید تا قیمت تازه حساب شود.";
const RECEIPT_USED: &str = "⛔️ <b>این رسید قبلاً ثبت شده است</b>";

/// Rejected receipts in 24 hours after which a customer's new receipts are refused for the rest of the 24 hours
const REJECT_LIMIT: i64 = 2;

/// A gateway's answer about one payment
#[derive(Debug, PartialEq)]
enum GwState {
    /// paid in full; the gateway's own payment / reference id
    Paid(String),
    Waiting,
    /// less than the order arrived
    Partial(String),
    /// failed, expired, refunded or refused by the gateway
    Failed(String),
    /// the check itself failed (network, an answer not understood): nothing is decided
    Error(String),
}

/// NOWPayments `GET /v1/payment/<id>`: only `finished` / `confirmed` of this order (its `order_id`) and this payment
/// pays; `partially_paid` is partial; `failed` / `expired` / `refunded` are final failures
fn np_state(v: &Value, oid: i64, pay_id: &str) -> GwState {
    // 3.85: fail closed: an answer that does not name this very payment and this very order is not believed
    let id = v["payment_id"]
        .as_i64()
        .map(|x| x.to_string())
        .or_else(|| v["payment_id"].as_str().map(|s| s.to_string()))
        .unwrap_or_default();
    if pay_id.trim().is_empty() || id != pay_id.trim() {
        return GwState::Error("the answer is for another payment (or names none)".into());
    }
    let order = v["order_id"]
        .as_str()
        .map(|s| s.to_string())
        .or_else(|| v["order_id"].as_i64().map(|x| x.to_string()));
    if order.as_deref() != Some(oid.to_string().as_str()) {
        return GwState::Error("the answer is for another order (or names none)".into());
    }
    match v["payment_status"].as_str().unwrap_or("") {
        "finished" | "confirmed" => GwState::Paid(id),
        "partially_paid" => GwState::Partial(format!(
            "{} از {} {}",
            v["actually_paid"],
            v["pay_amount"],
            v["pay_currency"].as_str().unwrap_or("")
        )),
        "failed" => GwState::Failed("ناموفق".into()),
        "expired" => GwState::Failed("منقضی".into()),
        "refunded" => GwState::Failed("بازگشت داده شد".into()),
        "waiting" | "confirming" | "sending" => GwState::Waiting,
        other => GwState::Error(format!("unknown status {}", other)),
    }
}

/// ZarinPal `verify`: 100 (verified now) and 101 (verified before) pay with their `ref_id`; -51 (the payment
/// failed) and -54 / -55 (authority unknown / expired) are failures; -50 (amount differs) is a failure the admins
/// see; anything else is a failed check, decided later
fn zp_state(v: &Value) -> GwState {
    if let Some(code) = v["data"]["code"].as_i64() {
        if code == 100 || code == 101 {
            // 3.85: fail closed: a verified payment names its bank reference (the ledger keeps it, never twice)
            let rf = v["data"]["ref_id"]
                .as_i64()
                .map(|x| x.to_string())
                .or_else(|| v["data"]["ref_id"].as_str().map(|s| s.trim().to_string()))
                .unwrap_or_default();
            return if rf.is_empty() {
                GwState::Error("verified without a reference".into())
            } else {
                GwState::Paid(rf)
            };
        }
    }
    let err = v["errors"]["code"]
        .as_i64()
        .or_else(|| v["data"]["code"].as_i64())
        .unwrap_or(0);
    match err {
        -51 => GwState::Failed("پرداخت ناموفق".into()),
        -54 | -55 => GwState::Failed("منقضی یا نامعتبر".into()),
        -50 => GwState::Failed("مبلغ پرداخت با سفارش نمی‌خواند".into()),
        0 => GwState::Error("no answer code".into()),
        c => GwState::Error(format!("verify {}", c)),
    }
}

fn sqlerr(e: rusqlite::Error) -> String {
    e.to_string()
}

fn users_of_tg_tx(c: &rusqlite::Connection, tg: i64) -> Result<Vec<User>, String> {
    let ids: Vec<i64> = {
        let mut st = c
            .prepare("SELECT id FROM users WHERE tg_id=?1 ORDER BY id")
            .map_err(sqlerr)?;
        let v = st
            .query_map([tg], |r| r.get::<_, i64>(0))
            .map_err(sqlerr)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(sqlerr)?;
        v
    };
    Ok(ids
        .into_iter()
        .filter_map(|id| crate::db::txn::user(c, id))
        .collect())
}

fn setting_tx(c: &rusqlite::Connection, k: &str) -> Result<String, String> {
    use rusqlite::OptionalExtension;
    let v = c
        .query_row("SELECT v FROM settings WHERE k=?1", [k], |r| {
            r.get::<_, String>(0)
        })
        .optional()
        .map_err(sqlerr)?
        .unwrap_or_default();
    // a sealed setting reads like `Db::get` reads it
    if crate::secrets::sealed_setting(k) {
        crate::secrets::open(k, &v)
    } else {
        Ok(v)
    }
}

/// The tier and protocols of an account a plan of `service` was delivered to. A plan of the account's own tier
/// keeps its list (an admin may have narrowed it). `upgrade` (a renewal of a paid account): a plan of another
/// tier unlocks it on top, the account becomes `vip` and gets the new service's protocols added (nothing it had
/// is taken away). Else (a trial turned into the purchase) the account takes exactly the plan's tier and protocols.
fn service_tx(
    c: &rusqlite::Connection,
    id: i64,
    service: &str,
    add: &str,
    upgrade: bool,
) -> Result<(), String> {
    let u = crate::db::txn::user(c, id).ok_or("not found")?;
    let have = u.tier();
    let bought = crate::access::Tier::of_service(service);
    let next = if upgrade { have.with(bought) } else { bought };
    // 3.82: a strict account of the same tier keeps its list (an admin may have narrowed it); an account from before
    // 3.82 is delivered as a strict tier from this renewal on (PRO: AmneziaWG + WireGuard, no V2Ray)
    if u.strict
        && next == have
        && (upgrade || u.service() == service)
        && u.protocols == next.strict_clamp(&u.protocols)
    {
        return Ok(());
    }
    let mut ps = if next == bought {
        next.strict_clamp(add)
    } else {
        next.strict_clamp(&union_list(&u.protocols, add))
    };
    if ps.is_empty() {
        ps = next.strict_protocols().join(",");
    }
    c.execute(
        "UPDATE users SET protocols=?1, tier=?2, strict=1 WHERE id=?3",
        rusqlite::params![ps, next.as_str(), id],
    )
    .map(|_| ())
    .map_err(sqlerr)
}

/// The gifts kept in `tg`'s bank go to account `uid` (taken once; kept when the account cannot take them)
fn bank_tx(c: &rusqlite::Connection, tg: i64, uid: i64) -> Result<Option<(f64, i64)>, String> {
    use rusqlite::OptionalExtension;
    let row: Option<(f64, i64)> = c.query_row("SELECT COALESCE(ref_bank_gb,0), COALESCE(ref_bank_days,0) FROM bot_users WHERE tg_id=?1", [tg],
        |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(sqlerr)?;
    let Some((gb, days)) = row else {
        return Ok(None);
    };
    if gb <= 0.0 && days <= 0 {
        return Ok(None);
    }
    if !crate::db::txn::gift(c, uid, days, gb)? {
        return Ok(None);
    }
    c.execute(
        "UPDATE bot_users SET ref_bank_gb=0, ref_bank_days=0 WHERE tg_id=?1",
        [tg],
    )
    .map_err(sqlerr)?;
    Ok(Some((gb, days)))
}

/// A friend `tg` bought `gb` GB: the inviter gets `pct`% of that volume on every purchase, and on the friend's first
/// one also `gb`/`days` of the settings. Never for an invite of oneself or an invite loop (A invited B and B, A).
fn referral_tx(
    c: &rusqlite::Connection,
    tg: i64,
    gb: f64,
    cfg: &RefCfg,
) -> Result<Option<RefOut>, String> {
    use rusqlite::OptionalExtension;
    let row: Option<(i64, i64)> = c
        .query_row(
            "SELECT COALESCE(ref_by,0), COALESCE(ref_rewarded,0) FROM bot_users WHERE tg_id=?1",
            [tg],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(sqlerr)?;
    let Some((by, done)) = row else {
        return Ok(None);
    };
    if by == 0 || by == tg {
        return Ok(None);
    }
    let back: i64 = c
        .query_row(
            "SELECT COALESCE(ref_by,0) FROM bot_users WHERE tg_id=?1",
            [by],
            |r| r.get(0),
        )
        .optional()
        .map_err(sqlerr)?
        .unwrap_or(0);
    if back == tg {
        return Ok(None);
    }
    let mut add_gb = ((gb.max(0.0) * cfg.pct / 100.0) * 2.0).round() / 2.0;
    let mut add_days = 0i64;
    let first = done == 0
        && c.execute(
            "UPDATE bot_users SET ref_rewarded=1 WHERE tg_id=?1 AND COALESCE(ref_rewarded,0)=0",
            [tg],
        )
        .map_err(sqlerr)?
            == 1;
    if first {
        add_gb += cfg.gb;
        add_days += cfg.days;
    }
    if add_gb <= 0.0 && add_days <= 0 {
        return Ok(None);
    }
    c.execute(
        "UPDATE bot_users SET ref_earned_gb=COALESCE(ref_earned_gb,0)+?1 WHERE tg_id=?2",
        rusqlite::params![add_gb, by],
    )
    .map_err(sqlerr)?;
    // the inviter's account that gains from it: an active one, a limited volume first (it can take the GB)
    let target = users_of_tg_tx(c, by)?
        .into_iter()
        .filter(|u| u.active() && u.notes != "trial")
        .max_by_key(|u| (u.limit_gb > 0.0, u.id));
    if let Some(u) = target {
        if crate::db::txn::gift(c, u.id, add_days, add_gb)? {
            return Ok(Some(RefOut {
                by,
                first,
                gb: add_gb,
                days: add_days,
                account: Some(u.username),
            }));
        }
    }
    c.execute(
        "INSERT OR IGNORE INTO bot_users(tg_id,joined) VALUES(?1,?2)",
        rusqlite::params![by, now()],
    )
    .map_err(sqlerr)?;
    c.execute("UPDATE bot_users SET ref_bank_gb=COALESCE(ref_bank_gb,0)+?1, ref_bank_days=COALESCE(ref_bank_days,0)+?2 WHERE tg_id=?3",
        rusqlite::params![add_gb, add_days, by]).map_err(sqlerr)?;
    Ok(Some(RefOut {
        by,
        first,
        gb: add_gb,
        days: add_days,
        account: None,
    }))
}

/// Every database change of one delivery (inside `Db::immediate`); Ok(None) = already delivered / not deliverable
fn deliver_tx(
    c: &rusqlite::Connection,
    d: &Deliver,
    p: &Plan,
) -> Result<Option<Delivered>, String> {
    use crate::db::txn;
    // an upgrade plan pays only the upgrade of its own account, and an upgrade only with such a plan (never a
    // new account with «no end, no limit» for the price of an upgrade)
    match (d.kind == "upgrade", crate::upgrade::target(&p.category)) {
        (true, Some(t)) if t == d.target => {}
        (false, None) => {}
        _ => return Err("the plan and the order do not match (upgrade)".into()),
    }
    // only the call that really flips the status delivers (a double tap, the watcher and the button at once)
    let claimed = c.execute("UPDATE orders SET status='done' WHERE id=?1 AND status NOT IN ('done','rejected','failed')", [d.oid]).map_err(sqlerr)?;
    if claimed != 1 {
        return Ok(None);
    }
    let mut bonus_gb = 0.0;
    let user = if d.kind == "upgrade" {
        let u = txn::user(c, d.target).ok_or("the account to upgrade is gone")?;
        if u.tg_id != d.tg {
            return Err("the account to upgrade is not the buyer's".into());
        }
        let to = crate::access::Tier::of_service(&p.service);
        if crate::upgrade::fresh(&p.category) {
            // 3.78: the same account and code with the new tier's cores and a fresh full period (no leftover days)
            crate::upgrade::fulfil(
                c,
                d.target,
                to,
                &d.protocols,
                crate::upgrade::Fresh {
                    days: p.days,
                    gb: p.gb,
                    users: p.conns,
                },
                now(),
            )?
        } else {
            // an upgrade bought before 3.78: the same code, volume and end date, only the tier and its protocols
            txn::upgrade_tier(c, d.target, to, &d.vip_protocols)?
        }
    } else if d.kind == "renew" && d.target > 0 {
        let u = txn::user(c, d.target).ok_or("the account to renew is gone")?;
        if !renews_with(&u, &p.service) {
            return Err("a renewal with another tier's plan (that is an upgrade)".into());
        }
        txn::renew_plan(c, d.target, p.days, p.gb)?;
        // a plan for more users raises the account to it (a renewal never lowers it)
        c.execute(
            "UPDATE users SET max_conn=?1 WHERE id=?2 AND max_conn>0 AND max_conn<?1",
            rusqlite::params![p.conns, d.target],
        )
        .map_err(sqlerr)?;
        txn::promote_trial(c, d.target)?;
        service_tx(c, d.target, &p.service, &d.protocols, true)?;
        // renewed after the reminder: the promised extra volume (`renew_bonus_pct` of the plan), once
        let k = format!("rbonus:{}", d.target);
        let until: i64 = setting_tx(c, &k)?.parse().unwrap_or(0);
        let add = ((p.gb * d.bonus_pct / 100.0) * 2.0).round() / 2.0;
        if until > now() && add > 0.0 {
            c.execute("UPDATE settings SET v='' WHERE k=?1", [&k])
                .map_err(sqlerr)?;
            if txn::gift(c, d.target, 0, add)? {
                bonus_gb = add;
            }
        }
        txn::user(c, d.target).ok_or("not found")?
    } else if let Some(t) = users_of_tg_tx(c, d.tg)?
        .into_iter()
        .find(|u| u.notes == "trial" || u.username.to_uppercase().ends_with("-TEST"))
    {
        // a buyer who still has a free-trial account gets that same account (USER<n>-TEST -> USER<n>)
        let exp = if p.days > 0 {
            now() + p.days * 86400
        } else {
            0
        };
        let lim = if p.gb > 0.0 { t.used_gb() + p.gb } else { 0.0 };
        let note = format!("order #{}", d.oid);
        c.execute("UPDATE users SET expires_at=?1, limit_gb=?2, max_conn=?3, notes=?4, warned=0, enabled=1, gift_gb=0, gift_days=0 WHERE id=?5",
            rusqlite::params![exp, lim, p.conns, note, t.id]).map_err(sqlerr)?;
        // the servers the purchase is for, as a new account would get them
        if !d.nodes.is_empty() {
            c.execute(
                "UPDATE users SET nodes=?1 WHERE id=?2",
                rusqlite::params![d.nodes, t.id],
            )
            .map_err(sqlerr)?;
        }
        txn::promote_trial(c, t.id)?;
        service_tx(c, t.id, &p.service, &d.protocols, false)?;
        txn::user(c, t.id).ok_or("not found")?
    } else {
        let u = txn::create_user(
            c,
            &d.name,
            p.gb,
            p.days,
            p.conns,
            &d.protocols,
            &d.nodes,
            &format!("order #{}", d.oid),
            d.tg,
        )?;
        let tier = crate::access::Tier::of_service(&p.service);
        c.execute(
            "UPDATE users SET tier=?1 WHERE id=?2",
            rusqlite::params![tier.as_str(), u.id],
        )
        .map_err(sqlerr)?;
        txn::user(c, u.id).ok_or("not found")?
    };
    // one use of the code for this paid order, taken only while the code is still good; the price was already
    // paid, so the order is delivered either way and the admin is told when it was not
    let mut code_ok = true;
    if d.personal {
        if d.back {
            c.execute(
                "UPDATE settings SET v='' WHERE k=?1",
                [format!("pc_back:{}", d.tg)],
            )
            .map_err(sqlerr)?;
        }
    } else if !d.discount.is_empty() {
        code_ok = c.execute("UPDATE discounts SET uses_left=uses_left-1 WHERE code=?1 AND uses_left>0 AND (COALESCE(expires,0)=0 OR expires>?2)",
            rusqlite::params![d.discount, now()]).map_err(sqlerr)? == 1;
    }
    let campaign = if d.kind == "upgrade" {
        None
    } else {
        crate::campaign::deliver(c, d.oid, user.id, p.gb)?
    };
    let bank = bank_tx(c, d.tg, user.id)?;
    let referral = if d.kind == "upgrade" {
        None
    } else {
        referral_tx(c, d.tg, p.gb, &d.refs)?
    };
    // a first-purchase offer is used up by the first purchase
    c.execute(
        "UPDATE bot_users SET offer_pct=0, offer_until=0 WHERE tg_id=?1",
        [d.tg],
    )
    .map_err(sqlerr)?;
    let user = txn::user(c, user.id).ok_or("not found")?;
    Ok(Some(Delivered {
        user,
        code_ok,
        bonus_gb,
        campaign,
        bank,
        referral,
    }))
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

fn b(t: &str, d: &str) -> (String, String) {
    (t.to_string(), d.to_string())
}

/// One thing of a message on a line of its own: «▫️ حجم: 30 گیگ» (the value bold; both are HTML, escaped by the caller)
pub(crate) fn fact(name: &str, value: &str) -> String {
    format!("▫️ {}: <b>{}</b>", name, value)
}

/// A setting's value for the admin, «—» when it is empty
fn or_dash(v: &str) -> String {
    match v.trim() {
        "" => "—".into(),
        v => esc(v),
    }
}

/// 4.2: a message as every page of the bot is laid out: a bold title, then its parts, an empty line between them (an
/// empty part is left out)
pub(crate) fn page(title: &str, parts: &[&str]) -> String {
    let mut t = format!("<b>{}</b>", title);
    for p in parts.iter().filter(|p| !p.trim().is_empty()) {
        t.push_str("\n\n");
        t.push_str(p);
    }
    t
}

/// Every customer-facing button whose text the admin can change from the bot: (key, default text, where it shows).
/// The text is kept in the setting `btn_<key>`; an empty setting means the default.
pub(crate) const BTNS: &[(&str, &str, &str)] = &[
    ("buy", "🛒 خرید اشتراک", "منوی اصلی"),
    ("trial", "🎁 تست رایگان", "منوی اصلی"),
    ("my", "📦 سرویس‌های من", "منوی اصلی"),
    ("renew", "🔄 تمدید اشتراک", "منوی اصلی"),
    ("guide", "📖 راهنمای اتصال", "منوی اصلی"),
    ("ref", "🤝 دعوت دوستان", "منوی اصلی"),
    ("app", "📱 دانلود اپلیکیشن", "منوی اصلی"),
    ("support", "💬 پشتیبانی", "منوی اصلی"),
    (
        "guide_acc",
        "🎬 آموزش ویدیویی",
        "زیر پیام اشتراک و دانلود اپ",
    ),
    (
        "cfg_w",
        "📥 فایل‌های \u{2066}WireGuard\u{2069}",
        "زیر پیام اشتراک",
    ),
    (
        "cfg_a",
        "📥 فایل‌های \u{2066}AmneziaWG\u{2069}",
        "زیر پیام اشتراک",
    ),
    (
        "cfg_h",
        "📥 کانفیگ \u{2066}Hysteria2\u{2069}",
        "زیر پیام اشتراک",
    ),
    (
        "cfg_l",
        "📄 همه‌ی لینک‌ها (\u{2066}Xray + Hysteria2\u{2069})",
        "زیر پیام اشتراک",
    ),
    (
        "amz",
        "📦 بکاپ \u{2066}AmneziaVPN\u{2069}",
        "زیر پیام اشتراک",
    ),
    ("miniapp", "👤 پنل کاربری", "زیر پیام اشتراک"),
    (
        "shop",
        "🎛️ پلن دلخواه",
        "داخل هر دسته‌ی پلن (خرید از مینی‌اپ)",
    ),
    ("shop_all", "🛍️ فروشگاه", "صفحه‌ی خرید اشتراک"),
    ("renew_this", "🔄 تمدید اشتراک", "زیر پیام اشتراک"),
    ("rename", "✏️ تغییر نام کانفیگ", "زیر پیام اشتراک"),
    ("other_plans", "📦 سایر پلن‌ها", "فهرست دسته‌بندی پلن‌ها"),
    ("disc", "🎟 کد تخفیف دارم", "صفحه‌ی پرداخت"),
    ("pay_card", "💳 کارت به کارت", "صفحه‌ی پرداخت"),
    ("pay_zp", "🏦 درگاه بانکی", "صفحه‌ی پرداخت"),
    ("pay_np", "🪙 درگاه ارزی", "صفحه‌ی پرداخت"),
    ("pay_wallet", "💰 کیف پول ارزی", "صفحه‌ی پرداخت"),
    ("pay_ton", "💎 پرداخت \u{2066}TON\u{2069}", "صفحه‌ی پرداخت"),
    ("pay_stars", "⭐️ استارز تلگرام", "صفحه‌ی پرداخت"),
    ("back", "↩️ بازگشت", "همه‌ی صفحه‌ها"),
    ("home", "🏠 منوی اصلی", "بعد از خرید و زیر آموزش‌ها"),
];

/// Does account `u` get configs of kind `code` (amz = the AmneziaVPN backup, w / a = WireGuard / AmneziaWG files,
/// h / l / v = Hysteria2, every link, the V2Ray subscription; a country after ':' is ignored)? Only a working account
/// (an admin may fetch a stopped one's), and only what its tier delivers.
pub(crate) fn delivers(u: &User, code: &str, admin: bool) -> bool {
    let wg = matches!(code.split(':').next(), Some("amz" | "w" | "a"));
    (admin || u.active()) && if wg { u.shows_wg() } else { u.shows_v2() }
}

/// May account `u` be renewed with a plan of `service`? Only within its own tier (a free trial, which a purchase
/// turns into a full account, takes any); a move to another tier goes through the upgrade (upgrade.rs), priced with
/// its trade-in credit.
pub(crate) fn renews_with(u: &User, service: &str) -> bool {
    u.notes == "trial" || u.tier() == crate::access::Tier::of_service(service)
}

/// The largest volume and period an admin types in the bot (the panel's plan form takes the same)
const MAX_PLAN_GB: f64 = 100_000.0;
const MAX_PLAN_DAYS: f64 = 36_500.0;

/// A number typed by an admin: finite and within [lo, hi], else None (never a default in its place)
fn bounded(s: &str, lo: f64, hi: f64) -> Option<f64> {
    s.trim()
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite() && (lo..=hi).contains(x))
}

/// One field of a listed plan as an admin types it: (column, value), checked. «-» clears a text field.
fn plan_field(f: &str, v: &str) -> Result<(&'static str, rusqlite::types::Value), String> {
    use rusqlite::types::Value as V;
    let v = v.trim();
    let clear = v == "-" || v == "—";
    let int = |col: &'static str, lo: f64, hi: f64| {
        bounded(v, lo, hi)
            .filter(|x| x.fract() == 0.0)
            .map(|x| (col, V::Integer(x as i64)))
            .ok_or_else(|| format!("{} عدد صحیح {} تا {}", col, lo, hi))
    };
    let real = |col: &'static str, hi: f64| {
        bounded(v, 0.0, hi)
            .map(|x| (col, V::Real(x)))
            .ok_or_else(|| format!("{} عدد 0 تا {}", col, hi))
    };
    let text = |col: &'static str, max: usize, empty_ok: bool| {
        let t = if clear { "" } else { v };
        if (!empty_ok && t.is_empty()) || t.chars().count() > max {
            Err(format!(
                "{}: حداکثر {} حرف{}",
                col,
                max,
                if empty_ok { "" } else { "، خالی نه" }
            ))
        } else {
            Ok((col, V::Text(t.to_string())))
        }
    };
    match f {
        "name" => text("name", 80, false),
        "category" => text("category", 40, true),
        "badge" => text("badge", 24, true),
        "days" => int("days", 0.0, MAX_PLAN_DAYS),
        "conns" => int("conns", 1.0, 100.0),
        "countries" => int("countries", 0.0, 100.0),
        "toman" => int("toman", 0.0, 1e9),
        "old_toman" => int("old_toman", 0.0, 1e9),
        "gb" => real("gb", MAX_PLAN_GB),
        "usd" => real("usd", 100_000.0).map(|(c, x)| {
            (
                c,
                match x {
                    V::Real(r) => V::Real((r * 100.0).round() / 100.0),
                    o => o,
                },
            )
        }),
        _ => Err("unknown field".into()),
    }
}

/// A new discount code as an admin types it: «CODE PERCENT USES», code [A-Za-z0-9_-]{1,24} (kept upper case),
/// percent 1..=90, uses at least 1
fn parse_discount(parts: &[&str]) -> Result<(String, i64, i64), String> {
    let [code, pct, uses, ..] = parts else {
        return Err("فرمت: CODE PERCENT USES".into());
    };
    if code.is_empty()
        || code.len() > 24
        || !code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("کد فقط حروف انگلیسی، عدد، _ و -، حداکثر 24 حرف".into());
    }
    let pct = pct
        .parse::<i64>()
        .ok()
        .filter(|p| (1..=90).contains(p))
        .ok_or("درصد تخفیف باید بین 1 و 90 باشد")?;
    let uses = uses
        .parse::<i64>()
        .ok()
        .filter(|u| (1..=1_000_000).contains(u))
        .ok_or("تعداد استفاده دست‌کم 1 باشد")?;
    Ok((code.to_uppercase(), pct, uses))
}

/// A download link an admin set, only when it is a plain https URL with a host (no spaces, quotes or control
/// characters: it goes into a button)
fn https_link(s: &str) -> Option<String> {
    let l = s.trim();
    let rest = l.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let ok = l.len() <= 512
        && !host.is_empty()
        && !host.contains('@')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
        && l.chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\'' | '<' | '>' | '\\' | '`'));
    ok.then(|| l.to_string())
}

/// Seconds an answered tap is remembered (Telegram stops taking answers to a tap well before)
const ANSWER_KEEP: i64 = 600;

/// Buttons whose handler may answer the tap with its own alert (a payment check, a missing config, an admin's
/// review): only these wait for the handler's answer; every other tap is answered the moment it arrives
const ALERT_HEADS: &[&str] = &[
    "hw", "cfg", "amp", "tchk", "chk", "ren", "upg", "upq", "ap", "rj",
];

/// Buttons of the main menu, in order; each one can also be hidden (`hide_<key>` = 1).
pub(crate) const MAIN_BTNS: &[&str] = &[
    "buy", "renew", "trial", "my", "app", "guide", "ref", "support",
];
/// How they stand: the block's buttons, and how many a row
const HOME: &[(&[&str], usize)] = &[
    (&["buy"], 1),
    (&["renew", "trial"], 2),
    (&["my", "app", "guide", "ref"], 2),
    (&["support"], 1),
];

/// The welcome (/start and «🏠 منوی اصلی»): short enough for one phone screen; small red ♦️ bullets (3.76)
/// (3.73) `{brand}` is the configured brand name (setting `brand_name`, default «کانکی»)
const WELCOME: &str = "👋 <b>به {brand} خوش آمدید</b>\n\n▫️ تحویل فوری بعد از پرداخت\n▫️ سرعت بالا و اتصال پایدار\n▫️ پشتیبانی همیشه در دسترس\n\n👇 از منوی زیر انتخاب کنید:";

/// The brand name when the admin set none
pub(crate) const BRAND_DEFAULT: &str = "کانکی وی‌پی‌ان";

/// Messages the admin can rewrite from the bot: (setting key, default, title). HTML (<b>, <i>, <code>) is allowed.
const TEXTS: &[(&str, &str, &str)] = &[
    ("welcome", WELCOME, "پیام خوش‌آمد (منوی اصلی)"),
    (
        "txt_menu",
        "👇 از منوی زیر انتخاب کنید:",
        "جواب پیام‌های بی‌ربط",
    ),
    ("txt_cats", BUY_HEAD, "بالای دسته‌بندی پلن‌ها"),
    (
        "txt_plans",
        "👇 پلن خود را انتخاب کنید:",
        "بالای فهرست پلن‌ها",
    ),
    (
        "txt_trial_ready",
        "🎁 <b>تست رایگان شما آماده است</b>",
        "بالای پیام اکانت تست",
    ),
    (
        "txt_bought",
        "✅ <b>خرید شما انجام شد</b>",
        "بالای پیام بعد از خرید",
    ),
    (
        "txt_renewed",
        "✅ <b>تمدید شما انجام شد</b>",
        "بالای پیام بعد از تمدید",
    ),
    (
        "txt_cfg",
        "👇 دستگاه خود را انتخاب کنید:",
        "پایین پیام اشتراک",
    ),
    (
        "txt_app",
        "🔑 بعد از نصب، کد ورود خود را وارد کنید.",
        "زیر لینک دانلود اپ",
    ),
    (
        "txt_guides",
        "🎬 <b>آموزش ویدیویی</b>\n\n👇 آموزش خود را انتخاب کنید:",
        "بالای فهرست آموزش‌ها",
    ),
    (
        "txt_gift",
        "🎁 <b>یک هدیه برای شما</b>\n\nاز همراهی و صبر شما سپاسگزاریم 🌷",
        "پیام هدیه‌ی حجم و زمان (جبران)",
    ),
];

/// A setting the bot's admins may change from the chat: the bot's settings (as in the mini app), its texts and buttons
fn bot_key(k: &str) -> bool {
    if let Some(b) = k.strip_prefix("btn_") {
        return !b.is_empty() && b.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    }
    crate::miniapp::BOT_KEYS.contains(&k) || is_text_key(k)
}

fn is_text_key(k: &str) -> bool {
    TEXTS.iter().any(|t| t.0 == k)
}

/// Which admin page a setting belongs to (where to go back after editing it).
fn back_view(k: &str) -> &'static str {
    match k {
        "trial_mb" | "trial_hours" | "app_trial_mb" | "app_trial_hours" | "app_offer_pct"
        | "app_offer_hours" => "a:trial",
        "card_number" | "card_holder" | "zp_merchant" | "zp_callback" | "np_key" | "np_coins"
        | "wallet_text" | "ton_address" | "star_usd" => "a:pay",
        "ref_gb" | "ref_days" | "ref_pct" | "ref_new_pct" | "trial_offer_pct"
        | "trial_offer_hours" | "back_pct" | "back_hours" | "renew_bonus_pct" => "a:ref",
        "app_link" | "win_link" | "support" | "channel" => "a:links",
        _ if k.starts_with("btn_") => "a:btns",
        _ if is_text_key(k) => "a:txts",
        _ => "a:gen",
    }
}

/// Human name of a setting, for the "send the new value" prompt.
fn key_title(k: &str) -> String {
    if let Some(x) = k.strip_prefix("btn_") {
        if let Some(t) = BTNS.iter().find(|t| t.0 == x) {
            return format!("دکمه‌ی «{}»", t.1);
        }
    }
    if let Some(t) = TEXTS.iter().find(|t| t.0 == k) {
        return format!("متن «{}»", t.2);
    }
    match k {
        "app_link" => "لینک دانلود اپ".into(),
        "support" => "پشتیبانی (آیدی یا لینک)".into(),
        "win_link" => "لینک دانلود نسخه‌ی ویندوز اپلیکیشن (https://…؛ خالی = در راهنمای اتصال ویندوز پیشنهاد نمی‌شود)".into(),
        "channel" => "کانال اجباری (مثل @mychannel)".into(),
        "trial_mb" => "حجم تست (MB)".into(),
        "trial_hours" => "مدت تست (ساعت)".into(),
        "app_trial_mb" => "حجم تست VIP اپلیکیشن (MB)".into(),
        "app_trial_hours" => "مدت تست VIP اپلیکیشن (ساعت)".into(),
        "app_offer_pct" => "تخفیف خرید اول بعد از تست اپ (درصد، 0 = خاموش)".into(),
        "app_offer_hours" => "مهلت تخفیف بعد از پایان تست اپ (ساعت)".into(),
        "trial_offer_hours" => "اعتبار تخفیف بعد از تست (ساعت)".into(),
        "back_pct" => "درصد تخفیف بازگشت مشتری (BACK)".into(),
        "back_hours" => "اعتبار تخفیف بازگشت (ساعت)".into(),
        "renew_bonus_pct" => "درصد حجم هدیه‌ی تمدید به‌موقع".into(),
        "ref_gb" => "گیگ هدیه‌ی دعوت".into(),
        "ref_days" => "روز هدیه‌ی دعوت".into(),
        "ref_pct" => "درصد حجم هر خرید دوست برای دعوت‌کننده (0 تا 100)".into(),
        "ref_new_pct" => "درصد تخفیف خرید اول دوستِ دعوت‌شده (0 تا 90)".into(),
        "trial_offer_pct" => "درصد تخفیف خرید اول بعد از تمام شدن تست (0 تا 90)".into(),
        "ton_address" => "آدرس کیف پول TON (مثل UQ… از Tonkeeper)".into(),
        "star_usd" => "دلارِ هر استارز (پیش‌فرض 0.013: همان که تلگرام به صاحب ربات می‌دهد)".into(),
        _ => k.to_string(),
    }
}

/// U+200F RIGHT-TO-LEFT MARK
const RLM: char = '\u{200F}';

/// Whether `c` is a letter of the Persian / Arabic script
fn persian_char(c: char) -> bool {
    matches!(c as u32, 0x0600..=0x06FF | 0x0750..=0x077F | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF)
}

/// Every line of an HTML message that holds Persian starts right to left (3.66). Telegram takes a line's
/// direction from its first letter, so `1️⃣ v2rayNG رو نصب کنید.` was laid out left to right and its period
/// jumped to the start. A RIGHT-TO-LEFT MARK in front of such a line fixes it; it sits outside every tag, so
/// what a tap on a `<code>` copies is unchanged. Lines in `<pre>` (copied whole) and lines without Persian (a
/// link alone) are left as they are; a line already marked is not marked twice.
pub(crate) fn rtl_lines(html: &str) -> String {
    let mut out = String::with_capacity(html.len() + 64);
    let mut in_pre = false;
    for (i, line) in html.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let starts_pre = line.contains("<pre");
        let mark =
            !in_pre && !starts_pre && !line.starts_with(RLM) && line.chars().any(persian_char);
        // a line that opens a quote box: the mark goes inside the box (before its first letter), not before it
        let quote = line
            .strip_prefix("<blockquote")
            .and_then(|r| r.find('>').map(|i| "<blockquote".len() + i + 1));
        match quote {
            Some(at) if mark => {
                out.push_str(&line[..at]);
                if !line[at..].starts_with(RLM) {
                    out.push(RLM);
                }
                out.push_str(&line[at..]);
            }
            _ => {
                if mark {
                    out.push(RLM);
                }
                out.push_str(line);
            }
        }
        if starts_pre {
            in_pre = true;
        }
        if line.contains("</pre>") {
            in_pre = false;
        }
    }
    out
}

/// 3.74: English digits in everything a customer reads: a message's text or caption, an alert, and the text of
/// every button (what a button copies or opens is left as it is)
fn en_body(body: &mut Value) {
    for k in ["text", "caption"] {
        if let Some(t) = body[k].as_str() {
            if t.chars()
                .any(|c| matches!(c, '\u{06F0}'..='\u{06F9}' | '\u{0660}'..='\u{0669}'))
            {
                body[k] = json!(fa_digits(t));
            }
        }
    }
    for kb in ["inline_keyboard", "keyboard"] {
        // read with `get_mut`: indexing for writing would add an empty `reply_markup` to a message without one
        if let Some(rows) = body
            .get_mut("reply_markup")
            .and_then(|r| r.get_mut(kb))
            .and_then(|k| k.as_array_mut())
        {
            for b in rows.iter_mut().filter_map(|r| r.as_array_mut()).flatten() {
                if let Some(t) = b["text"].as_str() {
                    let t = fa_digits(t);
                    b["text"] = json!(t);
                }
            }
        }
    }
}

/// `rtl_lines` on the text or caption of an HTML Bot API call (plain texts, alerts and the like stay as they are)
fn rtl_body(body: &mut Value) {
    if body["parse_mode"].as_str() != Some("HTML") {
        return;
    }
    // Telegram's limits (in characters): a message that would pass them with the marks goes as it was
    for (k, max) in [("text", 4096), ("caption", 1024)] {
        if let Some(t) = body[k].as_str() {
            let fixed = rtl_lines(t);
            if fixed.chars().count() <= max {
                body[k] = json!(fixed);
            }
        }
    }
}

/// The media of a message the admin sent for a tutorial: (kind, file id or text).
fn media_of(m: &Value) -> Option<(String, String)> {
    let id = |v: &Value| v["file_id"].as_str().map(|s| s.to_string());
    if let Some(f) = id(&m["video"]) {
        return Some(("video".into(), f));
    }
    if let Some(f) = id(&m["animation"]) {
        return Some(("animation".into(), f));
    }
    if let Some(f) = id(&m["document"]) {
        return Some(("document".into(), f));
    }
    if let Some(f) = m["photo"].as_array().and_then(|a| a.last()).and_then(id) {
        return Some(("photo".into(), f));
    }
    let t = m["text"].as_str().unwrap_or("").trim();
    if !t.is_empty() {
        return Some(("text".into(), String::new()));
    }
    None
}

fn kind_title(k: &str) -> &'static str {
    match k {
        "video" => "ویدیو",
        "animation" => "گیف",
        "document" => "فایل",
        "photo" => "عکس",
        _ => "متن",
    }
}

/// "38.2 مگابایت"
fn mb(bytes: u64) -> String {
    format!("{} مگابایت", fa_amount(bytes as f64 / 1_000_000.0, 1))
}

/// U+2066 LEFT-TO-RIGHT ISOLATE … U+2069 POP DIRECTIONAL ISOLATE around a left-to-right token (`@support`, `15%`,
/// `0.458 TON`, a link) inside a Persian line, so the line never reverses it (`kanki_support@`, `%15`)
pub(crate) fn ltr(s: &str) -> String {
    format!("\u{2066}{}\u{2069}", s)
}

/// A percent inside Persian text, isolated left to right
fn pct_fa(n: i64) -> String {
    ltr(&format!("{}%", n))
}

/// 3.74: every number the bot writes is in English digits (`75,000`, `20 گیگ`, `12.25`): a Persian digit or
/// decimal sign in a text (an admin's own text, an older saved one) becomes its English one
pub(crate) fn fa_digits(s: &str) -> String {
    let cs: Vec<char> = s.chars().collect();
    cs.iter()
        .enumerate()
        .map(|(i, c)| match *c {
            '\u{06F0}'..='\u{06F9}' => char::from(b'0' + (*c as u32 - 0x06F0) as u8),
            '\u{0660}'..='\u{0669}' => char::from(b'0' + (*c as u32 - 0x0660) as u8),
            '\u{066B}'
                if i > 0
                    && cs.get(i + 1).is_some_and(|n| {
                        n.is_ascii_digit() || ('\u{06F0}'..='\u{06F9}').contains(n)
                    }) =>
            {
                '.'
            }
            x => x,
        })
        .collect()
}

/// A number with at most `dec` decimals, trailing zeros (and «.0») dropped, in Persian digits: 50.0 → «50», 12.25 → «12.25»
fn fa_amount(x: f64, dec: usize) -> String {
    let mut s = format!("{:.*}", dec, if x.is_finite() { x } else { 0.0 });
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        s = "0".into();
    }
    fa_digits(&s)
}

/// A volume in Persian: 50.0 → «50 گیگ», 12.194 → «12.19 گیگ»
pub(crate) fn gb_fa(gb: f64) -> String {
    format!("{} گیگ", fa_amount(gb, 2))
}

/// A price on a plan button: «75,000 ت»
fn fa_price(n: i64) -> String {
    fa_digits(&toman(n).replace(" تومان", " ت"))
}

/// A message that must never be edited into a menu: a file, a picture or video, or a text with a config or a
/// subscription link in it (what the customer bought)
fn keeps(m: &Value) -> bool {
    if ["document", "photo", "video", "animation"]
        .iter()
        .any(|k| m.get(*k).is_some())
    {
        return true;
    }
    let t = m["text"]
        .as_str()
        .or_else(|| m["caption"].as_str())
        .unwrap_or("");
    ["/sub/", "://", "[Interface]"]
        .iter()
        .any(|x| t.contains(x))
}

/// A text for a link's query (a t.me share link)
fn url_enc(s: &str) -> String {
    s.bytes()
        .map(|c| {
            if c.is_ascii_alphanumeric() || b"-_.~".contains(&c) {
                (c as char).to_string()
            } else {
                format!("%{:02X}", c)
            }
        })
        .collect()
}

/// A text that hands the customer something to keep (a subscription link, a config, a code to log in)
fn delivered(t: &str) -> bool {
    ["/sub/", "://", "[Interface]"]
        .iter()
        .any(|x| t.contains(x))
}

/// Whether `w` is one emoji or symbol (no letter or digit in it): «🌐», «🎛️», «↗»
fn icon_word(w: &str) -> bool {
    !w.is_empty() && !w.chars().any(|c| c.is_alphanumeric()) && !w.is_ascii()
}

/// Strictly one icon a button (3.73): «🌐 🎛️ ساخت پلن» → «🎛️ ساخت پلن», «🌐 💎 فروشگاه ↗» → «💎 فروشگاه».
/// The first icon is kept; further leading icons and a trailing arrow are dropped.
pub(crate) fn one_icon(t: &str) -> String {
    let words: Vec<&str> = t.split_whitespace().collect();
    let lead = words.iter().take_while(|w| icon_word(w)).count();
    if lead == words.len() {
        return t.trim().to_string();
    }
    let mut keep: Vec<&str> = vec![];
    if lead > 0 {
        // a web-app button's globe in front of its own icon: the button's own (last) icon stays
        keep.push(words[lead - 1]);
    }
    let mut rest: Vec<&str> = words[lead..].to_vec();
    while rest.len() > 1
        && rest
            .last()
            .is_some_and(|w| matches!(*w, "↗" | "↗️" | "🌐" | "🔗"))
    {
        rest.pop();
    }
    keep.extend(rest);
    keep.join(" ")
}

/// The longest text a `copy_text` button may carry (Bot API: 1–256 characters)
const COPY_MAX: usize = 256;

fn ik(rows: Kb) -> Value {
    let r: Vec<Vec<Value>> = rows
        .into_iter()
        .map(|row| {
            row.into_iter()
                .filter_map(|(t, d)| {
                    let t = one_icon(&t);
                    Some(if let Some(v) = d.strip_prefix("copy:") {
                        // "copy:<text>": Telegram's own one-tap copy button (Bot API 7.11); a text it cannot carry is not sent
                        let n = v.chars().count();
                        if n == 0 || n > COPY_MAX {
                            return None;
                        }
                        json!({"text": t, "copy_text": {"text": v}})
                    } else if let Some(u) = d.strip_prefix("url:") {
                        json!({"text": t, "url": u})
                    } else if let Some((st, data)) =
                        d.strip_prefix('@').and_then(|r| r.split_once('@'))
                    {
                        // "@<colour>@<data>": a button with its own colour (paint() leaves it)
                        json!({"text": t, "callback_data": data, "style": st})
                    } else if let Some(r) = d.strip_prefix("webapp:") {
                        // "webapp:<colour key>:<url>": the key is read by paint() and not sent
                        let (k, u) = r.split_once(':').unwrap_or(("miniapp", r));
                        json!({"text": t, "web_app": {"url": u}, "_k": k})
                    } else {
                        json!({"text": t, "callback_data": d})
                    })
                })
                .collect::<Vec<Value>>()
        })
        // a row left empty on purpose (a button only shown sometimes) is not sent: Telegram refuses empty rows
        .filter(|row| !row.is_empty())
        .collect();
    json!({ "inline_keyboard": r })
}

fn toman(n: i64) -> String {
    format!("{} تومان", crate::pay::grouped(n))
}

/// A plan in the admin's list, short: "🟢 🚀 30GB | یک‌ماهه | 85,000 ت"
fn plan_label(p: &Plan, active: bool) -> String {
    let vol = if p.gb > 0.0 {
        gb_fa(p.gb)
    } else {
        "نامحدود".into()
    };
    let dur = match p.days {
        0 => "بی‌پایان".to_string(),
        30 => "یک‌ماهه".to_string(),
        d if d % 30 == 0 => format!("{}ماهه", fa_num(&(d / 30).to_string())),
        d => format!("{} روزه", fa_num(&d.to_string())),
    };
    let price = if p.toman > 0 {
        format!("{} ت", fa_num(&toman(p.toman).replace(" تومان", "")))
    } else {
        format!("{}$", p.usd)
    };
    let users = if p.conns > 1 {
        format!(" | {}کاربره", fa_num(&p.conns.to_string()))
    } else {
        String::new()
    };
    // one icon a button: the state first, the service's icon after the price
    format!(
        "{} {} | {}{} | {} · {}",
        if active { "🟢" } else { "⚪️" },
        vol,
        dur,
        users,
        price,
        tier_icon(crate::access::Tier::of_service(&p.service))
    )
}

fn fa_num(s: &str) -> String {
    // every number in the bot is written with English digits (the owner's rule, 3.56): this only turns any
    // Persian digit into an English one
    s.chars()
        .map(|c| match c {
            '۰'..='۹' => char::from(b'0' + (c as u32 - '۰' as u32) as u8),
            _ => c,
        })
        .collect()
}

/// The day an account ends
fn expiry_text(u: &User) -> String {
    if u.expires_at > 0 {
        fa_num(&crate::channel::fa_datetime(u.expires_at).0)
    } else {
        "بدون پایان".into()
    }
}

fn left_text(u: &User) -> String {
    if u.expires_at == 0 {
        return "نامحدود".into();
    }
    let s = u.expires_at - now();
    if s <= 0 {
        return "منقضی شده".into();
    }
    let (d, h) = (s / 86400, s % 86400 / 3600);
    if d > 0 && h == 0 {
        format!("{} روز", d)
    } else if d > 0 {
        format!("{} روز و {} ساعت", d, h)
    } else {
        format!("{} ساعت", h)
    }
}

#[derive(Clone)]
struct Plan {
    id: i64,
    name: String,
    days: i64,
    gb: f64,
    toman: i64,
    usd: f64,
    conns: i64,
    /// how many countries (servers) the plan gives; 0 = all
    countries: i64,
    category: String,
    /// colour of its button: "success", "primary", "danger", "none", or '' (the one of every plan)
    style: String,
    /// made for one custom purchase (any volume and days, from the mini app): never listed, still payable
    custom: bool,
    /// deleted by the admin, kept only for a purchase that is still open (`plans::GONE`)
    gone: bool,
    /// the tier it sells (3.78): "vip" (every protocol and the Kanki app), "pro" (+ AmneziaVPN / WireGuard) or
    /// "basic" (only the V2Ray subscription)
    service: String,
    /// its label in the shop («🔥 پیشنهاد ویژه»), '' = none
    badge: String,
    /// a higher price shown struck through (0 = none)
    old_toman: i64,
}

/// A card number as a bank app takes it: its digits only (spaces and dashes of the admin's copy dropped);
/// anything else (an IBAN with letters) stays as typed
fn card_digits(s: &str) -> String {
    let t = s.trim();
    if t.chars()
        .all(|c| c.is_ascii_digit() || c == ' ' || c == '-')
    {
        t.chars().filter(|c| c.is_ascii_digit()).collect()
    } else {
        t.to_string()
    }
}

/// «75,000 تومان»
fn fa_toman(n: i64) -> String {
    toman(n)
}

/// The plans of the price list (`shop::standard_plans`: V2Ray, gaming and VIP) replace the listed ones once, by
/// themselves (3.49: the owner asked for the three services on the live bot); after that the admin's own
/// changes stay
/// 3.73: the curated catalog (four plans a service) replaces every old plan once (`shop::curated_once`)
fn kanki_plans_once(db: &crate::db::Db) -> bool {
    db.set("kanki_plans_v3", "1");
    db.set("kanki_plans_v1", "1");
    crate::shop::pricing_once(db);
    crate::shop::curated_once(db)
}

/// The brand customers see (setting `brand_name`, «کانکی» when empty), HTML-escaped
pub(crate) fn brand_of(db: &crate::db::Db) -> String {
    esc(&brand_raw(db))
}

/// A Telegram bot username as getMe gives it (5–32 of `[A-Za-z0-9_]`)
fn valid_bot_name(s: &str) -> bool {
    (5..=32).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// The brand as typed (plain text: an invoice title), at most 32 characters
pub(crate) fn brand_raw(db: &crate::db::Db) -> String {
    // read on every message: kept while the database is unchanged (an admin's new name is seen at once)
    db.memo("bot_brand", crate::db::MEMO_TTL, || brand_now(db))
}

fn brand_now(db: &crate::db::Db) -> String {
    let b = db.get("brand_name");
    let b = b.trim();
    let b = if b.is_empty() || b.eq_ignore_ascii_case("kanki vpn") {
        BRAND_DEFAULT
    } else {
        b
    };
    b.chars().filter(|c| !c.is_control()).take(32).collect()
}

/// 3.55: the new welcome and main-menu buttons (the owner's layout) replace what was set before, once; after that
/// the admin's own changes stay
fn ux_once(db: &crate::db::Db) -> bool {
    // 4.2: the buttons' new colours, one a row; single colours chosen for the old layout made a chessboard of it
    if db.get("bot_ux_v13") != "1" {
        db.set("bot_ux_v13", "1");
        for (k, _) in STYLE_KEYS {
            db.set(&format!("bst_{}", k), "");
        }
    }
    // 3.82: the strict tiers' buy head replaces a saved one; the bot's two-service trial is 500 MB for 2 hours
    // (a saved size of the old defaults moves to it; an admin's own numbers stay)
    if db.get("bot_ux_v11") != "1" {
        db.set("bot_ux_v11", "1");
        db.set("txt_cats", "");
    }
    if db.get("bot_ux_v12") != "1" {
        db.set("bot_ux_v12", "1");
        if matches!(db.get("trial_mb").trim(), "300" | "1024") {
            db.set("trial_mb", "500");
        }
        if matches!(db.get("trial_hours").trim(), "3" | "24") {
            db.set("trial_hours", "2");
        }
    }
    // 3.81: the short TON button replaces a saved long one (its first letter was cut on 360 px phones), once
    if db.get("bot_ux_v10") != "1" {
        db.set("bot_ux_v10", "1");
        if db.get("btn_pay_ton").contains("تأیید خودکار") {
            db.set("btn_pay_ton", "");
        }
    }
    // 3.80: the buy menu's head without coloured balls or core names replaces a saved copy of the 3.79 one, once
    let v9 = db.get("bot_ux_v9") != "1";
    if v9 {
        db.set("bot_ux_v9", "1");
        db.set("txt_cats", "");
    }
    // 3.78: the three-tier buy menu replaces a saved head of the old one, once
    let v8 = db.get("bot_ux_v8") != "1";
    if v8 {
        db.set("bot_ux_v8", "1");
        db.set("txt_cats", "");
    }
    // 3.74: the new welcome and the buttons whose Latin names are now isolated replace the saved ones, once
    let v7 = db.get("bot_ux_v7") != "1";
    if v7 {
        db.set("bot_ux_v7", "1");
        for k in [
            "welcome",
            "txt_cats",
            "btn_cfg_w",
            "btn_cfg_a",
            "btn_cfg_h",
            "btn_cfg_l",
            "btn_amz",
            "btn_pay_ton",
            "btn_shop",
            "btn_shop_all",
            "btn_back",
        ] {
            db.set(k, "");
        }
    }
    // 3.73: the new welcome, buy menu and texts replace what was set before (once; the admin's later changes stay)
    let v6 = db.get("bot_ux_v6") != "1";
    if v6 {
        db.set("bot_ux_v6", "1");
        for k in [
            "welcome",
            "txt_menu",
            "txt_cats",
            "txt_plans",
            "txt_cfg",
            "txt_app",
            "txt_guides",
            "btn_back",
            "btn_shop",
        ] {
            db.set(k, "");
        }
    }
    if db.get("bot_ux_v5") == "1" {
        return v6 || v7 || v8 || v9;
    }
    db.set("bot_ux_v5", "1");
    db.set("bot_ux_v4", "1");
    db.set("welcome", "");
    for k in MAIN_BTNS {
        db.set(&format!("btn_{}", k), "");
    }
    // the owner's sales numbers (3.56): a short trial, the offers after it, the invite gift
    for (k, v) in [
        ("trial_mb", "500"),
        ("trial_hours", "2"),
        ("trial_offer_pct", "15"),
        ("trial_offer_hours", "12"),
        ("back_pct", "20"),
        ("back_hours", "48"),
        ("renew_bonus_pct", "10"),
        ("ref_gb", "5"),
        ("ref_days", "7"),
    ] {
        db.set(k, v);
    }
    true
}

/// The chat's menu button (it opens the mini app): for a customer with a working account, and for everyone else.
/// Short on purpose: the button sits beside the message box and a long text left no room to type.
/// In English: Telegram (Android) left a short Persian text on this button blank.
const MENU_MINE: &str = "My Kanki 👤";
const MENU_NEW: &str = "Kanki 🚀";

/// v2rayNG for Android: its two install files (3.66)
const V2RAYNG_ARM64: &str =
    "https://github.com/2dust/v2rayNG/releases/download/2.4.2/v2rayNG_2.4.2_arm64-v8a.apk";
const V2RAYNG_UNIVERSAL: &str =
    "https://github.com/2dust/v2rayNG/releases/download/2.4.2/v2rayNG_2.4.2_universal.apk";
/// AmneziaVPN for Android, on Google Play
const AMNEZIA_PLAY: &str = "https://play.google.com/store/apps/details?id=org.amnezia.vpn";

/// The tier's short name for one line (3.82: «💠 V2Ray», «💠 آمنزیا و وایرگارد», «👑 Kanki VPN»), a Latin name isolated
fn tier_name(t: crate::access::Tier) -> String {
    let (icon, name) = t.badge().split_once(' ').unwrap_or(("", t.badge()));
    if name.is_ascii() {
        format!("{} {}", icon, ltr(name))
    } else {
        t.badge().to_string()
    }
}

/// What a plan is, one thing a line, built from its numbers (never its stored name)
fn plan_facts(p: &Plan) -> String {
    [
        fact(
            "سرویس",
            &tier_name(crate::access::Tier::of_service(&p.service)),
        ),
        fact(
            "حجم",
            &if p.gb > 0.0 {
                gb_fa(p.gb)
            } else {
                "نامحدود".into()
            },
        ),
        fact(
            "مدت",
            &if p.days > 0 {
                format!("{} روز", p.days)
            } else {
                "بدون پایان".into()
            },
        ),
        fact("کاربر همزمان", &p.conns.max(1).to_string()),
    ]
    .join("\n")
}

/// The tier's icon alone (beside a service in «سرویس‌های من»)
fn tier_icon(t: crate::access::Tier) -> &'static str {
    match t {
        crate::access::Tier::Basic | crate::access::Tier::Pro => "💠",
        crate::access::Tier::Vip => "👑",
    }
}

/// The apps that fit a tier, in the order they are recommended: v = a V2Ray app, k = the Kanki app (VIP only),
/// z = AmneziaVPN, g = WireGuard (PRO and VIP)
fn tier_apps(t: crate::access::Tier) -> &'static [&'static str] {
    match t {
        crate::access::Tier::Basic => &["v"],
        crate::access::Tier::Pro => &["z", "v", "g"],
        crate::access::Tier::Vip => &["k", "z", "v", "g"],
    }
}

/// What the delivered orders brought in. `amount` is toman for card, bank gateway, TON and Stars (the price the
/// customer paid, at that day's rate), dollars for the crypto gateway and the wallet; TON's nano and the Stars are
/// the second word of `ref`.
#[derive(Default, Debug, PartialEq)]
pub(crate) struct Revenue {
    pub count: i64,
    pub card: i64,
    pub ton: i64,
    pub ton_nano: u64,
    pub stars: i64,
    pub star_count: i64,
    pub usd: f64,
}

impl Revenue {
    pub fn toman(&self) -> i64 {
        self.card + self.ton + self.stars
    }
}

pub(crate) fn revenue(db: &crate::db::Db) -> Revenue {
    let rows: Vec<(String, String, String)> = db.with(|c| {
        let Ok(mut st) = c.prepare("SELECT COALESCE(method,''), COALESCE(amount,''), COALESCE(ref,'') FROM orders WHERE status='done'") else { return vec![] };
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|it| it.filter_map(|x| x.ok()).collect()).unwrap_or_default()
    });
    let mut r = Revenue::default();
    for (m, amount, rf) in rows {
        r.count += 1;
        let t = amount.trim().parse::<f64>().unwrap_or(0.0);
        let second = rf.split_whitespace().nth(1).unwrap_or("");
        match m.as_str() {
            "card" | "zp" => r.card += t as i64,
            "ton" => {
                r.ton += t as i64;
                r.ton_nano += second.parse::<u64>().unwrap_or(0);
            }
            "stars" => {
                r.stars += t as i64;
                r.star_count += second.parse::<i64>().unwrap_or(0);
            }
            _ => r.usd += t,
        }
    }
    r
}

/// The three tiers a plan can sell, in the shop's order (V2Ray first, then PRO, then VIP): (tier, callback code,
/// full-width button, the head of its plans). 3.80: no coloured balls and no core names (Xray, Hysteria2,
/// AWG, WG) in the customer's copy — ▫️ V2Ray, 🔸 PRO, 👑 VIP and what each one does for them. Every line starts with a
/// right-to-left mark and each Latin name is isolated (U+2066 … U+2069), so Telegram on Android, iOS and desktop never
/// reverses it; the platforms sit on short lines of their own. The codes `v` / `g` / `p` of the buttons before 3.78
/// still open the same tier.
const SERVICES: &[(&str, &str, &str, &str)] = &[
    ("basic", "v", "\u{200F}💠 اشتراک 🔸 \u{2066}V2Ray\u{2069} 🔸 اقتصادی",
     "\u{200F}💠 <b>اشتراک 🔸 \u{2066}V2Ray\u{2069} 🔸 اقتصادی</b>\n\n\u{200F}🌐 لینک ساب اختصاصی و پرسرعت\n\u{200F}مناسب وب‌گردی، دانلود، یوتیوب و اینستاگرام\n\n\u{200F}⚙️ پروتکل: \u{2066}Xray\u{2069}\n\n\u{200F}📱 دستگاه‌ها: آیفون · اندروید · ویندوز\n\n\u{200F}📲 کلاینت‌ها: \u{2066}V2Box · v2rayNG · v2rayN\u{2069}"),
    ("pro", "g", "\u{200F}💠 اشتراک 🔸 آمنزیا و وایرگارد 🔸 حرفه‌ای",
     "\u{200F}💠 <b>اشتراک 🔸 آمنزیا و وایرگارد 🔸 حرفه‌ای</b>\n\n\u{200F}🛡️ اتصال پایدار و ضدقطعی با یک فایل آماده\n\u{200F}مناسب وب‌گردی، گیم و عبور از اختلالات شدید اینترنت\n\n\u{200F}📱 دستگاه‌ها: اندروید · آیفون · ویندوز\n\n\u{200F}📲 کلاینت‌ها: \u{2066}AmneziaVPN · WireGuard\u{2069}"),
    ("vip", "p", "\u{200F}👑 اپلیکیشن 🔸 \u{2066}Kanki VPN\u{2069} 🔸 اختصاصی",
     "\u{200F}👑 <b>اپلیکیشن 🔸 \u{2066}Kanki VPN\u{2069} 🔸 اختصاصی</b>\n\n\u{200F}⚡ اتصال با یک کلیک، بدون دردسر کپی کانفیگ\n\u{200F}پینگ پایین و ثابت برای گیم، دی‌ان‌اس گیمینگ و سرورهای خلوت اختصاصی\n\n\u{200F}✨ امکانات:\n\u{200F}▫️ حالت گیمینگ (پینگ پایین و بدون نوسان)\n\u{200F}▫️ ضد فیلترینگ هوشمند\n\u{200F}▫️ دی‌ان‌اس گیمینگ اختصاصی\n\u{200F}▫️ سرورهای خلوت و پرسرعت\n\n\u{200F}💻 قابل نصب روی: اندروید و ویندوز\n\u{200F}🔑 تحویل فوری کد فعال‌سازی بعد از خرید"),
];

/// 3.82: a tier's head with its locations: the exit countries of the servers tagged for it in the panel
/// (`allowed_tiers`), flag and Persian name, «   ·   » between them; no block when the tier has no server yet
fn tier_head(app: &crate::App, svc: &str) -> String {
    let head = SERVICES
        .iter()
        .find(|s| s.0 == svc)
        .map(|s| s.3)
        .unwrap_or("");
    let locs = crate::api::tier_locations(app, crate::access::Tier::of_service(svc));
    if locs.is_empty() {
        return head.to_string();
    }
    let line = locs
        .iter()
        .map(|(_, f, n)| format!("{} {}", f, n))
        .collect::<Vec<_>>()
        .join("   ·   ");
    format!("{}\n\n{}📍 لوکیشن‌ها:\n{}{}", head, RLM, RLM, line)
}

/// 3.80: the head of «🛒 خرید اشتراک» (the owner's copy, V2Ray first; no coloured balls, no core names; the Latin
/// names isolated, every line opened right to left)
const BUY_HEAD: &str = "🛒 <b>انتخاب نوع اشتراک</b>\n\n\u{200F}💠 <b>اشتراک \u{2066}V2Ray\u{2069} · اقتصادی</b>\n\u{200F}لینک ساب پرسرعت برای وب‌گردی، دانلود، یوتیوب و اینستاگرام\n\n\u{200F}💠 <b>اشتراک آمنزیا و وایرگارد · حرفه‌ای</b>\n\u{200F}اتصال پایدار و ضدقطعی با یک فایل آماده؛ مناسب گیم\n\n\u{200F}👑 <b>اپلیکیشن \u{2066}Kanki VPN\u{2069} · اختصاصی</b>\n\u{200F}اتصال با یک کلیک، پینگ پایین و سرورهای خلوت اختصاصی\n\n👇 سرویس خود را انتخاب کنید:";

/// The button of a mid-cycle upgrade under an account (3.78)
const UPGRADE_BTN: &str = "⬆️ ارتقا به سطح بالاتر";

/// Why an upgrade cannot be offered, for the customer (`crate::upgrade::refusal` / `quote`)
fn upgrade_why(e: &str) -> &'static str {
    match e {
        "trial" => "تست رایگان ارتقا ندارد؛ از «خرید اشتراک» یک پلن بگیرید.",
        "top" => "این اشتراک در بالاترین سطح (👑 VIP) است.",
        "inactive" => "اول اشتراک را تمدید کنید، بعد ارتقا دهید.",
        "plan" => "این پلن برای ارتقای این اشتراک ارائه نمی‌شود.",
        _ => "این اشتراک پیدا نشد.",
    }
}

/// The upgrade menu of account `u` (3.78): what is left of it, how the credit works, one full-width button a target
/// plan with the price to pay (each Latin name and number isolated, English digits)
fn upgrade_menu(
    u: &User,
    bs: &crate::upgrade::Basis,
    qs: &[crate::upgrade::Quote],
    back_lbl: &str,
) -> (String, Value) {
    let left_gb = if u.limit_gb > 0.0 {
        gb_fa((u.limit_gb - u.used_gb()).max(0.0))
    } else {
        "نامحدود".into()
    };
    let mut t = page(
        "⬆️ ارتقا به سطح بالاتر",
        &[
            &[
                fact("اشتراک", &ltr(&esc(&u.username))),
                fact("سرویس فعلی", &tier_name(u.tier())),
                fact(
                    "باقی‌مانده",
                    &format!("{} روز · {}", bs.remaining_days.floor() as i64, left_gb),
                ),
            ]
            .join("\n"),
            "🎁 ارزش باقی‌مانده از قیمت پلن جدید کم شده است.\n🔄 دوره و حجم از نو شروع می‌شود.",
        ],
    );
    let mut rows: Kb = vec![];
    for q in qs {
        rows.push(vec![b(
            &format!(
                "{}{} · {} GB · {} روز · {} کاربر | {}",
                RLM,
                q.tier.badge(),
                fa_amount(q.gb, 2),
                q.days,
                q.users,
                fa_price(q.payable)
            ),
            &format!("upq:{}:{}", u.id, q.plan_id),
        )]);
    }
    if qs.is_empty() {
        t.push_str("\n\n⚠️ الان پلنی برای ارتقا موجود نیست.");
    } else {
        t.push_str("\n\n👇 پلن جدید را انتخاب کنید:");
    }
    rows.push(vec![b(back_lbl, &format!("acc:{}", u.id))]);
    (t, ik(rows))
}

/// A plan's button inside its category, one a row, short enough for a phone (≤ 38 characters, never clipped):
/// «🔥 50 گیگ · 30 روزه · 1 کاربر | 125,000 ت»
fn plan_button(p: &Plan, price: i64) -> String {
    let vol = if p.gb > 0.0 {
        gb_fa(p.gb)
    } else {
        "نامحدود".into()
    };
    let dur = if p.days > 0 {
        format!("{} روزه", fa_digits(&p.days.to_string()))
    } else {
        "بی‌پایان".into()
    };
    let cost = if price > 0 {
        fa_price(price)
    } else {
        ltr(&format!("{}$", p.usd))
    };
    let mark = p.badge.split_whitespace().next().filter(|e| icon_word(e));
    let t = format!("{} · {} · {} کاربر | {}", vol, dur, p.conns.max(1), cost);
    match mark {
        Some(m) => format!("{}{} {}", RLM, m, t),
        None => format!("{}{}", RLM, t),
    }
}

/// Buttons in rows of `cols` (the last row may be shorter)
fn grid(items: Vec<(String, String)>, cols: usize) -> Kb {
    items.chunks(cols.max(1)).map(|c| c.to_vec()).collect()
}

fn service_of_code(c: &str) -> &'static str {
    SERVICES
        .iter()
        .find(|s| s.1 == c)
        .map(|s| s.0)
        .unwrap_or("")
}

/// The bot that is running (polling Telegram), for the mini app: a purchase must go to its pending list
fn running_slot() -> &'static Mutex<Option<Arc<Bot>>> {
    static R: std::sync::OnceLock<Mutex<Option<Arc<Bot>>>> = std::sync::OnceLock::new();
    R.get_or_init(|| Mutex::new(None))
}

pub fn running() -> Option<Arc<Bot>> {
    running_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// The three colours Telegram has for a button (besides its own plain one). 4.2: a keyboard reads from the top: green
/// goes on (buy, renew, pay, copy), blue is looked at (services, apps, files), red ends it (back, support); a row has one
/// colour, so nothing looks like a chessboard
const GREEN: &str = "success";
const BLUE: &str = "primary";
const RED: &str = "danger";
/// The keys a button colour can be set for (setting `bst_<key>`), and the colour each has by default
pub const STYLE_KEYS: &[(&str, &str)] = &[
    ("buy", GREEN),
    ("renew", GREEN),
    ("trial", GREEN),
    ("my", BLUE),
    ("app", BLUE),
    ("guide", BLUE),
    ("ref", BLUE),
    ("support", RED),
    ("renew_this", GREEN),
    ("plan", GREEN),
    ("pay", GREEN),
    ("copy", GREEN),
    ("disc", BLUE),
    ("shop", BLUE),
    ("miniapp", BLUE),
    ("amz", GREEN),
    ("cfg", BLUE),
    ("back", RED),
];

/// Every plan with whether it is on sale (active = 1; custom ones are active = 2)
fn all_plans(db: &crate::db::Db) -> Vec<(Plan, bool)> {
    // kept while the database is unchanged (a new custom plan, an admin's edit: computed afresh at once)
    db.memo("bot_all_plans", crate::db::MEMO_TTL, || all_plans_now(db))
}

fn all_plans_now(db: &crate::db::Db) -> Vec<(Plan, bool)> {
    let read = db.rows("SELECT id,name,COALESCE(days,0),COALESCE(gb,0),COALESCE(toman,0),COALESCE(usd,0),COALESCE(conns,1),COALESCE(active,1),COALESCE(countries,0),COALESCE(category,''),COALESCE(style,''),COALESCE(service,'vip'),COALESCE(badge,''),COALESCE(old_toman,0) FROM plans ORDER BY toman", [], |r| {
        let active: i64 = r.get(7)?;
        Ok((Plan {
            id: r.get(0)?, name: r.get(1)?, days: r.get(2)?, gb: r.get(3)?, toman: r.get(4)?, usd: r.get(5)?, conns: r.get(6)?,
            countries: r.get(8)?, category: r.get(9)?, style: r.get(10)?, custom: active == 2, gone: active == crate::plans::GONE,
            service: crate::api::plan_service(&r.get::<_, String>(11)?),
            badge: r.get(12)?, old_toman: r.get(13)?,
        }, active == 1))
    });
    // nothing is on sale while the plans cannot be read (never a price from half a list)
    read.unwrap_or_else(|e| {
        eprintln!("bot: plans not read: {}", e);
        vec![]
    })
}

/// Bot token: panel setting first, then install-time env
pub fn bot_token(app: &App) -> String {
    let t = app.db.get("bot_token");
    if t.is_empty() {
        app.env.get("BOT_TOKEN").cloned().unwrap_or_default()
    } else {
        t
    }
}

/// Shared secret with the channel bot that signs giveaway prize claims: panel setting (set with /claimkey), then env.
pub fn giveaway_secret(app: &App) -> String {
    let s = app.db.get("giveaway_secret");
    if s.is_empty() {
        app.env.get("GIVEAWAY_SECRET").cloned().unwrap_or_default()
    } else {
        s
    }
}

/// A giveaway prize from the channel bot: t.me/<this bot>?start=c_<gid>_<n>_<tg>_<gb>_<days>_<tag>_<sig>.
/// n: 0 = the exact score prediction, 1.. = the draw winners. sig = first 20 hex of
/// HMAC-SHA256(secret, "kgw1:<gid>.<n>.<tg>.<gb>.<days>.<tag>").
#[derive(Debug, PartialEq)]
pub struct Claim {
    pub gid: i64,
    pub n: i64,
    pub tg: i64,
    pub gb: i64,
    pub days: i64,
    pub tag: String,
}

pub fn claim_sig(secret: &str, payload: &str) -> String {
    let mut m = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("hmac key");
    m.update(format!("kgw1:{}", payload).as_bytes());
    hex::encode(m.finalize().into_bytes())[..20].to_string()
}

/// Checks the shape, the limits and the signature. Every number must be written plainly ("5", not "05"),
/// so one claim has exactly one spelling.
pub fn parse_claim(p: &str, secret: &str) -> Result<Claim, &'static str> {
    if secret.len() < 16 {
        return Err("off");
    }
    let f: Vec<&str> = p.split('_').collect();
    if f.len() != 7 {
        return Err("bad");
    }
    let num = |s: &str| -> Result<i64, &'static str> {
        let v: i64 = s.parse().map_err(|_| "bad")?;
        if v.to_string() != s {
            Err("bad")
        } else {
            Ok(v)
        }
    };
    let (gid, n, tg, gb, days) = (num(f[0])?, num(f[1])?, num(f[2])?, num(f[3])?, num(f[4])?);
    let tag = f[5];
    let ok_tag = (1..=10).contains(&tag.len()) && tag.chars().all(|c| c.is_ascii_alphanumeric());
    if gid < 1
        || !(0..=50).contains(&n)
        || tg < 1
        || !(1..=100).contains(&gb)
        || !(1..=90).contains(&days)
        || !ok_tag
    {
        return Err("bad");
    }
    let payload = format!("{}.{}.{}.{}.{}.{}", f[0], f[1], f[2], f[3], f[4], tag);
    if f[6].len() != 20 || !ct_eq(&claim_sig(secret, &payload), f[6]) {
        return Err("bad");
    }
    Ok(Claim {
        gid,
        n,
        tg,
        gb,
        days,
        tag: tag.to_string(),
    })
}

pub fn bot_admins_raw(app: &App) -> String {
    let a = app.db.get("bot_admins");
    if a.is_empty() {
        app.env.get("BOT_ADMINS").cloned().unwrap_or_default()
    } else {
        a
    }
}

impl Bot {
    pub fn new(app: Arc<App>) -> Option<Arc<Bot>> {
        let token = bot_token(&app);
        if token.is_empty() {
            return None;
        }
        let admins = bot_admins_raw(&app)
            .split(',')
            .filter_map(|x| x.trim().parse().ok())
            .collect();
        Some(Arc::new(Bot {
            // a timeout on every call: one hung connection to Telegram (common on filtered networks) froze
            // the bot until a restart. Above the 30 s long poll; uploads set their own, longer one.
            app,
            token,
            admins,
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(75))
                .connect_timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap_or_default(),
            api: "https://api.telegram.org".into(),
            waits: Mutex::new(HashMap::new()),
            pend: Mutex::new(HashMap::new()),
            answered: Mutex::new(Default::default()),
            gifts: Mutex::new(HashMap::new()),
            camp_notes: Mutex::new(HashMap::new()),
            order_msgs: Mutex::new(HashMap::new()),
            members: Mutex::new(HashMap::new()),
            me_name: Mutex::new(String::new()),
            screens: Mutex::new(HashMap::new()),
        }))
    }

    /// Button colours (Telegram 9.4+, older apps show plain buttons): each customer button gets the colour
    /// the admin chose (`bst_<key>`) or its default; a plan button its plan's own colour, if it has
    /// one; an approval and a new thing green, a rejection and a removal red; any other button of the admin blue.
    /// A row has one colour (only an approval or a removal keeps its own in it).
    /// With `icons`, a button whose text is one of the bot's own (`BTNS`) also gets the premium emoji the admin
    /// set for it (`buttons::icons`) in place of its plain one.
    fn paint(&self, body: &mut Value, icons: bool) {
        // looked up without `body["reply_markup"]`: indexing a JSON value for writing adds the key, and every
        // message without buttons went out with reply_markup {"inline_keyboard": null}, which is not a keyboard
        let Some(rows) = body
            .get_mut("reply_markup")
            .and_then(|r| r.get_mut("inline_keyboard"))
            .and_then(|k| k.as_array_mut())
        else {
            return;
        };
        // text of the button → its premium emoji (one settings read per message, and only when any is set)
        let by_text: HashMap<String, String> = if icons {
            crate::buttons::icons(self.db())
                .into_iter()
                .map(|(k, id)| (self.bt(&k), id))
                .collect()
        } else {
            HashMap::new()
        };
        for row in rows.iter_mut() {
            let Some(row) = row.as_array_mut() else {
                continue;
            };
            // a premium emoji only when every button of the row has one: a row of mixed icons and plain emoji
            // looks crooked, so then every button keeps its plain (standard) emoji
            let whole = !by_text.is_empty()
                && row.iter().all(|btn| {
                    btn["text"]
                        .as_str()
                        .is_some_and(|t| by_text.contains_key(t))
                });
            // the way back is known by its words: many pages lead to many places with it
            let ends = [self.bt("back"), self.bt("home")];
            let mut own = false;
            let mut tone = String::new();
            for btn in row.iter_mut() {
                let words = btn["text"].as_str().unwrap_or("").to_string();
                if let Some(id) = btn["text"]
                    .as_str()
                    .and_then(|t| by_text.get(t))
                    .filter(|_| whole)
                {
                    let plain =
                        crate::buttons::without_lead_emoji(btn["text"].as_str().unwrap_or(""));
                    btn["icon_custom_emoji_id"] = json!(id);
                    btn["text"] = json!(plain);
                }
                if btn.get("style").is_some() {
                    if let Some(o) = btn.as_object_mut() {
                        o.remove("_k");
                    }
                    own = true;
                    continue;
                }
                let data = btn["callback_data"].as_str().unwrap_or("").to_string();
                own |= data.starts_with("ap:") || data.starts_with("rj:") || words.starts_with('🗑');
                let key = btn
                    .as_object_mut()
                    .and_then(|o| o.remove("_k"))
                    .and_then(|k| k.as_str().map(|s| s.to_string()));
                let style = if ends.contains(&words) || words.starts_with(['⬅', '↩']) {
                    self.style_of("back")
                } else if words.starts_with('🗑') {
                    RED.to_string()
                } else if words.starts_with('➕') {
                    GREEN.to_string()
                } else if let Some(k) = key {
                    self.style_of(&k)
                } else if btn.get("copy_text").is_some() {
                    self.style_of("copy")
                } else if btn.get("url").is_some() {
                    BLUE.to_string()
                } else {
                    self.style_for(&data)
                };
                if tone.is_empty() {
                    tone = style.clone();
                }
                if !style.is_empty() {
                    btn["style"] = json!(style);
                }
            }
            // one row, one colour: its first button's (approve and reject, and a row with colours of its own, stay)
            if !own && !tone.is_empty() {
                for btn in row.iter_mut() {
                    btn["style"] = json!(tone);
                }
            }
        }
    }

    /// The colour of a customer button key: the admin's, else the default ("" = none)
    fn style_of(&self, key: &str) -> String {
        let v = self.db().get(&format!("bst_{}", key));
        let v = v.trim();
        if ["success", "primary", "danger"].contains(&v) {
            return v.to_string();
        }
        if v == "none" {
            return String::new();
        }
        STYLE_KEYS
            .iter()
            .find(|x| x.0 == key)
            .map(|x| x.1.to_string())
            .unwrap_or_default()
    }

    fn style_for(&self, data: &str) -> String {
        let (head, rest) = data.split_once(':').unwrap_or((data, ""));
        match head {
            "ap" => "success".into(),
            "rj" => "danger".into(),
            "pl" | "rpl" => {
                let id: i64 = rest
                    .split(':')
                    .next()
                    .and_then(|x| x.parse().ok())
                    .unwrap_or(0);
                // the admin's own colour of this plan, else the one of every plan
                match all_plans(self.db()).into_iter().find(|x| x.0.id == id) {
                    Some((p, _))
                        if ["success", "primary", "danger"].contains(&p.style.as_str()) =>
                    {
                        p.style
                    }
                    Some((p, _)) if p.style == "none" => String::new(),
                    _ => self.style_of("plan"),
                }
            }
            "psv" | "pcat" | "upq" | "upg" => self.style_of("plan"),
            "npc" | "tchk" | "chk" => self.style_of("pay"),
            "rbk" | "acc" if head == "rbk" => self.style_of("renew_this"),
            "acc" => self.style_of("my"),
            "hw" | "apk" | "gd" | "guide1" => self.style_of("guide"),
            "cfgsk" => self.style_of("buy"),
            "pay" => self.style_of("pay"),
            "rnw" => self.style_of("renew_this"),
            "amz" | "amp" => self.style_of("amz"),
            "cfg" => self.style_of("cfg"),
            "app2" => self.style_of("app"),
            k if rest.is_empty() && STYLE_KEYS.iter().any(|x| x.0 == k) => self.style_of(k),
            _ => BLUE.to_string(),
        }
    }

    /// The only tier on sale (no tier menu in between): «🎛️ ساخت پلن دلخواه» locked to that tier beside
    /// «🛍️ فروشگاه مینی‌اپ»; only the shop when custom plans are off
    fn shop_pair(&self, renew: i64, svc: &str) -> Option<Vec<(String, String)>> {
        let mut row = self.shop_row(renew, svc).unwrap_or_default();
        row.extend(self.shop_row(renew, "")?);
        Some(row)
    }

    /// The «custom volume and days» row that opens the mini app's shop (on renewing account `renew` when
    /// > 0); none when the mini app cannot open (no https address) or custom purchase is off
    /// > The mini app's shop: with `svc` its custom-plan tab of that tier («🧮 دلخواه»), without it the whole shop
    /// > Under the tier menu: the custom plan (volume and days of one's own) and the mini app's shop
    fn shop_row(&self, renew: i64, svc: &str) -> Option<Vec<(String, String)>> {
        let mini = crate::miniapp::url(&self.app);
        if !mini.starts_with("https://")
            || !self.db().on("sales_on")
            || (!svc.is_empty() && !crate::shop::custom_on(self.db()))
        {
            return None;
        }
        let r = if renew > 0 {
            format!("&renew={}", renew)
        } else {
            String::new()
        };
        if svc.is_empty() {
            return Some(vec![b(
                &self.bt("shop_all"),
                &format!("webapp:shop:{}?buy=1{}", mini, r),
            )]);
        }
        Some(vec![b(
            &self.bt("shop"),
            &format!("webapp:shop:{}?buy=1&shop={}&tab=custom{}", mini, svc, r),
        )])
    }

    /// For the mini app: false (and the "join the channel" message in the chat) when the required channel is
    /// not joined, as every button of the bot does
    pub(crate) async fn mini_gate(&self, uid: i64) -> bool {
        if self.joined(uid).await {
            return true;
        }
        self.ask_join(uid).await;
        false
    }

    /// For the mini app: a config name is still needed before the first account (the bot asks it too)
    /// No config name chosen yet: the first purchase or trial asks for one (with the Telegram name as a one-tap answer)
    pub(crate) fn needs_name(&self, uid: i64) -> bool {
        !valid_cfg_name(&self.db().with(|c| {
            c.query_row(
                "SELECT COALESCE(cfg_name,'') FROM bot_users WHERE tg_id=?1",
                [uid],
                |r| r.get::<_, String>(0),
            )
            .unwrap_or_default()
        }))
    }

    /// The name made from the customer's Telegram name (or @username), when it has English letters
    pub(crate) fn name_hint(&self, uid: i64) -> Option<String> {
        let (first, last, uname): (String, String, String) = self.db().with(|c| c.query_row(
            "SELECT COALESCE(name,''), COALESCE(lname,''), COALESCE(uname,'') FROM bot_users WHERE tg_id=?1", [uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok())?;
        cfg_name_from(&format!("{}{}", first, last)).or_else(|| cfg_name_from(&uname))
    }

    /// The "type a name" message and its buttons: «use my Telegram name» when there is one, and back
    fn name_ask(&self, uid: i64, next: &str) -> (String, Value) {
        self.waits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(uid, Wait::CfgName(next.to_string()));
        let mut rows: Kb = vec![];
        if let Some(h) = self.name_hint(uid) {
            rows.push(vec![b(
                &format!("⏭ نام تلگرام: {}", h),
                &format!("cfgsk:{}", next),
            )]);
        }
        rows.push(vec![b(&self.bt("back"), "home")]);
        (self.name_prompt(""), ik(rows))
    }

    /// For the mini app: the config name typed there, checked as the bot checks it (Err = why not)
    pub(crate) fn set_name(&self, uid: i64, name: &str) -> Result<String, String> {
        let n = self.check_name(name.trim(), 0)?;
        // a customer who never wrote to the bot has no row yet (the names Telegram gave stay as they are)
        self.db().exec(
            "INSERT OR IGNORE INTO bot_users(tg_id,joined) VALUES(?1,?2)",
            &[&uid, &now()],
        )?;
        self.db().exec(
            "UPDATE bot_users SET cfg_name=?1 WHERE tg_id=?2",
            &[&n, &uid],
        )?;
        Ok(n)
    }

    /// For the mini app: can this customer still get the free trial?
    pub(crate) fn trial_open(&self, uid: i64) -> bool {
        self.db().on("trial_on") && !self.trial_taken(uid)
    }

    /// For the mini app: the free trial, delivered in the chat exactly as from the bot's button
    /// (false = the bot could not message the customer; the trial is then not used up)
    pub(crate) async fn mini_trial(&self, uid: i64) -> bool {
        self.trial_ok(uid, uid, 0).await
    }

    /// From the mini app: buy plan `pid` (a new account, or more for the buyer's account `renew`); the bot
    /// shows the plan and the payment methods in the chat, exactly as after tapping the plan in the bot.
    /// False when the bot could not message the customer.
    /// 3.78: an upgrade of the customer's account `id` to listed plan `plan` of a higher tier: the payable price
    /// (the plan's price less the trade-in credit, `crate::upgrade`) as a hidden plan, then the invoice and the
    /// payment methods in the chat as for any plan. Err says why it cannot be upgraded.
    pub(crate) async fn start_upgrade(&self, uid: i64, id: i64, plan: i64) -> Result<bool, String> {
        let u = self
            .app
            .db
            .user(id)
            .filter(|u| u.tg_id == uid && uid > 0)
            .ok_or("account")?;
        let (pid, _) = crate::upgrade::invoice(self.db(), &u, plan, now())?;
        self.pend.lock().unwrap_or_else(|e| e.into_inner()).insert(
            uid,
            Pending {
                plan: pid,
                kind: "upgrade".into(),
                target: u.id,
                ..Default::default()
            },
        );
        Ok(self.show_plan(uid, None, uid, pid).await)
    }

    /// Whether a pending purchase may pay plan `p`: an upgrade plan only as the upgrade of its own account, and an
    /// upgrade only with its plan
    fn plan_fits(&self, p: &Plan, pe: &Pending) -> bool {
        match crate::upgrade::target(&p.category) {
            Some(t) => pe.kind == "upgrade" && pe.target == t,
            None if pe.kind == "renew" && pe.target > 0 => self
                .db()
                .user(pe.target)
                .is_some_and(|u| renews_with(&u, &p.service)),
            None => pe.kind != "upgrade",
        }
    }

    pub(crate) async fn start_purchase(&self, uid: i64, pid: i64, renew: i64) -> bool {
        {
            let mut g = self.pend.lock().unwrap_or_else(|e| e.into_inner());
            let mine = renew > 0
                && self
                    .app
                    .db
                    .user(renew)
                    .map(|u| u.tg_id == uid)
                    .unwrap_or(false);
            g.insert(
                uid,
                Pending {
                    plan: pid,
                    kind: if mine { "renew".into() } else { "new".into() },
                    target: if mine { renew } else { 0 },
                    ..Default::default()
                },
            );
        }
        self.show_plan(uid, None, uid, pid).await
    }

    fn admin(&self, id: i64) -> bool {
        self.admins.contains(&id)
    }

    /// The bot's @username, asked from Telegram once
    async fn my_username(&self) -> String {
        let known = self
            .me_name
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !known.is_empty() {
            return known;
        }
        let me = self
            .call("getMe", json!({}))
            .await
            .and_then(|v| v["username"].as_str().map(|s| s.to_string()))
            .unwrap_or_default();
        // 3.73: kept in the database too, so a moment Telegram does not answer never gives «https://t.me/?start=…»
        let me = if valid_bot_name(&me) {
            if self.db().get("bot_username") != me {
                self.db().set("bot_username", &me);
            }
            me
        } else {
            let saved = self.db().get("bot_username");
            if valid_bot_name(&saved) {
                saved
            } else {
                String::new()
            }
        };
        if !me.is_empty() {
            *self.me_name.lock().unwrap_or_else(|e| e.into_inner()) = me.clone();
        }
        me
    }

    /// One customer's pace: at most 20 taps or messages in 10 seconds (a flood is dropped, so one person cannot
    /// make the bot reach Telegram's own limit and leave everyone else waiting); admins and payments are never held
    fn flood(&self, u: &Value) -> Option<(i64, String)> {
        let (uid, qid) = if u["callback_query"].is_object() {
            (
                u["callback_query"]["from"]["id"].as_i64().unwrap_or(0),
                u["callback_query"]["id"].as_str().unwrap_or("").to_string(),
            )
        } else if u["message"].is_object() && !u["message"]["successful_payment"].is_object() {
            (
                u["message"]["from"]["id"].as_i64().unwrap_or(0),
                String::new(),
            )
        } else {
            return None;
        };
        if uid == 0 || self.admin(uid) || crate::limit::hit("bot", &uid.to_string(), 20, 10) {
            return None;
        }
        Some((uid, qid))
    }

    // ============================================================ editable texts, buttons and tutorials
    /// Text of a customer button (the admin's own text, or the default).
    fn bt(&self, k: &str) -> String {
        let v = self.db().get(&format!("btn_{}", k));
        if !v.trim().is_empty() {
            return v;
        }
        BTNS.iter()
            .find(|t| t.0 == k)
            .map(|t| t.1.to_string())
            .unwrap_or_else(|| k.to_string())
    }

    /// A message text (the admin's own text, or the default); `{brand}` is the brand name
    fn tx(&self, k: &str) -> String {
        let v = self.db().get(k);
        let t = if !v.trim().is_empty() {
            v
        } else {
            TEXTS
                .iter()
                .find(|t| t.0 == k)
                .map(|t| t.1.to_string())
                .unwrap_or_default()
        };
        t.replace("{brand}", &self.brand())
    }

    /// The brand customers see (setting `brand_name`, «کانکی» when empty), HTML-escaped
    pub(crate) fn brand(&self) -> String {
        brand_of(self.db())
    }

    /// Tutorials, in order; the first one is the "connection tutorial" under the account message.
    /// Kept as JSON in the setting `guides`: [{id, title, kind, file, caption}].
    fn guides(&self) -> Vec<Value> {
        serde_json::from_str::<Value>(&self.db().get("guides"))
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }

    #[cfg(test)]
    fn save_guides(&self, g: &[Value]) {
        self.edit_guides(|x| *x = g.to_vec());
    }

    /// Every change of the tutorial list: read, changed by `f` and saved under one lock (two admins editing at once
    /// never lose each other's change)
    fn edit_guides<T>(&self, f: impl FnOnce(&mut Vec<Value>) -> T) -> T {
        static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _held = L.lock().unwrap_or_else(|e| e.into_inner());
        let mut g = self.guides();
        let out = f(&mut g);
        self.db().set("guides", &Value::Array(g).to_string());
        out
    }

    fn guide(&self, id: i64) -> Option<Value> {
        self.guides()
            .into_iter()
            .find(|g| g["id"].as_i64() == Some(id))
    }

    /// Changes one field of a tutorial.
    fn guide_set(&self, id: i64, field: &str, value: Value) {
        self.edit_guides(|g| {
            for x in g.iter_mut() {
                if x["id"].as_i64() == Some(id) {
                    x[field] = value.clone();
                }
            }
        });
    }

    /// Sends one tutorial (video, gif, file, photo or text) with a button back to the main menu.
    async fn send_guide(&self, chat: i64, g: &Value) {
        let kind = g["kind"].as_str().unwrap_or("text");
        let file = g["file"].as_str().unwrap_or("");
        let title = g["title"].as_str().unwrap_or("");
        let cap = g["caption"]
            .as_str()
            .filter(|c| !c.trim().is_empty())
            .unwrap_or(title)
            .to_string();
        let kb = ik(vec![vec![b(&self.bt("home"), "home")]]);
        let (method, field) = match kind {
            "video" => ("sendVideo", "video"),
            "animation" => ("sendAnimation", "animation"),
            "photo" => ("sendPhoto", "photo"),
            "document" => ("sendDocument", "document"),
            _ => ("", ""),
        };
        if method.is_empty() || file.is_empty() {
            self.send(chat, &esc(&cap), Some(kb)).await;
            return;
        }
        let short: String = cap.chars().take(1000).collect();
        let mut body = json!({"chat_id": chat, "caption": esc(&short), "parse_mode": "HTML", "reply_markup": kb});
        body[field] = json!(file);
        if kind == "video" {
            body["supports_streaming"] = json!(true);
        }
        if self.call(method, body).await.is_none() {
            self.send(
                chat,
                "⚠️ <b>آموزش فرستاده نشد</b>\n\n▫️ به پشتیبانی پیام دهید.",
                None,
            )
            .await;
        }
    }

    /// The tutorial button for under the account / app messages (only when a tutorial exists).
    fn guide_row(&self) -> Option<Vec<(String, String)>> {
        if self.guides().is_empty() {
            None
        } else {
            Some(vec![b(&self.bt("guide_acc"), "guide1")])
        }
    }

    // ============================================================ Bot API
    /// Copies one message to every bot user (optionally pinning it in each chat); returns how many got it.
    async fn broadcast(&self, from: i64, msg_id: i64, pin: bool) -> i64 {
        let db = &self.app.db;
        let ids: Vec<i64> = match db.rows("SELECT tg_id FROM bot_users WHERE blocked=0", [], |r| {
            r.get(0)
        }) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("bot: broadcast list not read: {}", e);
                return 0;
            }
        };
        let mut ok = 0;
        for t in ids {
            match self
                .call_res(
                    "copyMessage",
                    json!({"chat_id": t, "from_chat_id": from, "message_id": msg_id}),
                )
                .await
            {
                Ok(res) => {
                    ok += 1;
                    if pin {
                        if let Some(nid) = res["message_id"].as_i64() {
                            self.best_effort("pinChatMessage", json!({"chat_id": t, "message_id": nid, "disable_notification": true})).await;
                        }
                    }
                }
                // only when Telegram says this chat is gone for the bot; a busy moment (429) or a cut connection is not
                Err(e) if gone_chat(&e) => {
                    self.note_write(
                        "a gone chat not marked",
                        "UPDATE bot_users SET blocked=1 WHERE tg_id=?1",
                        &[&t],
                    );
                }
                Err(_) => {}
            }
            tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        }
        ok
    }

    /// The reason getUpdates last failed ("" = it works). A refusal by Telegram (wrong token, another
    /// program polling the bot, a webhook) is kept apart from a connection cut on the way.
    fn set_poll_error(&self, e: &str) {
        if self.db().get("bot_poll_error") != e {
            self.db().set("bot_poll_error", e);
        }
    }

    async fn call(&self, m: &str, body: Value) -> Option<Value> {
        self.call_res(m, body).await.ok()
    }

    /// A Bot API call with Telegram's reason when it fails
    async fn call_res(&self, m: &str, mut body: Value) -> Result<Value, String> {
        en_body(&mut body);
        rtl_body(&mut body);
        let plain = body.clone();
        let mut painted = body;
        self.paint(&mut painted, true);
        let had_icons = painted.to_string().contains("icon_custom_emoji_id");
        match self.call_raw(m, painted).await {
            // a premium emoji Telegram does not take (the owner's Premium ended, the emoji was removed): the message
            // still goes, with the buttons' plain emoji
            Err(why) if had_icons && why.to_lowercase().contains("emoji") => {
                let mut b = plain;
                self.paint(&mut b, false);
                self.call_raw(m, b).await
            }
            r => r,
        }
    }

    /// `call_res` without the fallback: the preview of a premium emoji must fail when Telegram refuses it
    async fn call_strict(&self, m: &str, mut body: Value) -> Result<Value, String> {
        self.paint(&mut body, true);
        self.call_raw(m, body).await
    }

    async fn call_raw(&self, m: &str, body: Value) -> Result<Value, String> {
        // a lost message is worse than a late one: Telegram's «too many requests» (429, it says how long to wait),
        // its own errors (5xx) and a connection that never started are tried again, up to 3 more times. getUpdates is
        // not: its loop asks again by itself. An error never carries the request's address (it holds the bot token).
        let tries = if m == "getUpdates" { 1 } else { 4 };
        let mut v = Value::Null;
        for i in 0..tries {
            let last = i + 1 == tries;
            match self
                .http
                .post(format!("{}/bot{}/{}", self.api, self.token, m))
                .json(&body)
                .send()
                .await
            {
                Err(e) if !last && e.is_connect() => {
                    tokio::time::sleep(std::time::Duration::from_millis(700 * (i as u64 + 1)))
                        .await;
                    continue;
                }
                Err(e) => return Err(e.without_url().to_string()),
                Ok(r) => {
                    let status = r.status().as_u16();
                    v = r.json().await.map_err(|e| e.without_url().to_string())?;
                    if v["ok"].as_bool() == Some(true) || last {
                        break;
                    }
                    let wait = match v["error_code"].as_i64().unwrap_or(status as i64) {
                        429 => {
                            v["parameters"]["retry_after"]
                                .as_u64()
                                .unwrap_or(1)
                                .clamp(1, 30)
                                * 1000
                        }
                        500..=599 => 700 * (i as u64 + 1),
                        _ => break,
                    };
                    tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
                }
            }
        }
        if v["ok"].as_bool() == Some(true) {
            return Ok(v["result"].clone());
        }
        let why = v["description"]
            .as_str()
            .unwrap_or("telegram error")
            .to_string();
        // 409 on getUpdates: another program polls this bot (an old panel still running after a move):
        // both would answer customers and both would post to the channel
        if m == "getUpdates" && v["error_code"].as_i64() == Some(409) {
            self.db().set("bot_conflict", &now().to_string());
        }
        Err(why)
    }

    async fn send(&self, chat: i64, text: &str, kb: Option<Value>) -> Option<Value> {
        let mut body = json!({"chat_id": chat, "text": text, "parse_mode": "HTML", "disable_web_page_preview": true});
        if let Some(k) = kb {
            body["reply_markup"] = k;
        }
        self.call("sendMessage", body).await
    }

    async fn edit(&self, chat: i64, mid: i64, text: &str, kb: Option<Value>) {
        self.edit_ok(chat, mid, text, kb).await;
    }

    /// `edit`, with whether the customer has the text now (edited, or sent as a new message).
    /// Every menu is a «screen»: the chat keeps one, and a new one takes the place of the last (see `screens`).
    async fn edit_ok(&self, chat: i64, mid: i64, text: &str, kb: Option<Value>) -> bool {
        // 0: no message to edit (or one that must stay, see `keeps`): a new one
        if mid == 0 {
            let Some(m) = self.send(chat, text, kb).await else {
                return false;
            };
            self.new_screen(chat, m["message_id"].as_i64().unwrap_or(0), text)
                .await;
            return true;
        }
        let mut body = json!({"chat_id": chat, "message_id": mid, "text": text, "parse_mode": "HTML", "disable_web_page_preview": true});
        if let Some(k) = kb.clone() {
            body["reply_markup"] = k;
        }
        // a message that cannot be edited any more gets a new one; the same text again (a button tapped
        // twice) is not a reason to send a second message
        match self.call_res("editMessageText", body).await {
            Ok(_) => {}
            Err(e) if e.contains("message is not modified") => {}
            Err(_) => {
                let Some(m) = self.send(chat, text, kb).await else {
                    return false;
                };
                self.new_screen(chat, m["message_id"].as_i64().unwrap_or(0), text)
                    .await;
                return true;
            }
        }
        self.new_screen(chat, mid, text).await;
        true
    }

    /// `mid` is now the chat's menu: the one before it (another message) is deleted. A message that delivered
    /// something (a link, a config) is never kept as a screen, so it is never deleted later.
    async fn new_screen(&self, chat: i64, mid: i64, text: &str) {
        if chat == 0 || mid == 0 {
            return;
        }
        let keep = delivered(text);
        let old = {
            let mut g = self.screens.lock().unwrap_or_else(|e| e.into_inner());
            if g.len() > 100_000 {
                g.clear();
            }
            if keep {
                g.remove(&chat)
            } else {
                g.insert(chat, mid)
            }
        };
        if let Some(o) = old.filter(|o| *o != mid) {
            self.best_effort("deleteMessage", json!({"chat_id": chat, "message_id": o}))
                .await;
        }
    }

    /// The chat's menu goes away (before a purchase is delivered: the payment page is not needed any more)
    async fn close_screen(&self, chat: i64) {
        let old = self
            .screens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&chat);
        if let Some(o) = old {
            self.best_effort("deleteMessage", json!({"chat_id": chat, "message_id": o}))
                .await;
        }
    }

    /// A customer's typed answer (a name, a code, a link) is removed once it is read, so the chat stays one page
    async fn drop_typed(&self, m: &Value) {
        let (chat, id) = (
            m["chat"]["id"].as_i64().unwrap_or(0),
            m["message_id"].as_i64().unwrap_or(0),
        );
        if chat != 0 && id != 0 {
            self.best_effort("deleteMessage", json!({"chat_id": chat, "message_id": id}))
                .await;
        }
    }

    /// Answers a button tap. Telegram takes only the first answer, so a tap is answered once: the first
    /// call wins and later ones do nothing (`on_callback` gives an empty answer at the end when none was given).
    async fn answer(&self, id: &str, text: &str, alert: bool) {
        if !id.is_empty() {
            let t = now();
            let mut g = self.answered.lock().unwrap_or_else(|e| e.into_inner());
            g.retain(|_, at| t - *at < ANSWER_KEEP);
            if g.insert(id.to_string(), t).is_some() {
                return;
            }
        }
        self.call(
            "answerCallbackQuery",
            json!({"callback_query_id": id, "text": text, "show_alert": alert}),
        )
        .await;
    }

    /// This customer's menu button: "my panel" with a working account, else "open the app / buy"
    async fn set_menu(&self, tg: i64) {
        let mini = crate::miniapp::url(&self.app);
        if !mini.starts_with("https://") || self.db().get("mini_menu") == "0" || tg <= 0 {
            return;
        }
        let mine = self.db().users_of_tg(tg).iter().any(|u| u.active());
        let text = if mine { MENU_MINE } else { MENU_NEW };
        self.best_effort("setChatMenuButton", json!({"chat_id": tg, "menu_button": {"type": "web_app", "text": text, "web_app": {"url": mini}}})).await;
    }

    /// An order's receipt to every admin, remembering each copy so the decision can be written on all of them
    async fn notify_order(&self, oid: i64, text: &str, kb: Value, photo: Option<String>) {
        let mut copies = vec![];
        for a in &self.admins {
            let r = match &photo {
                Some(p) => self.call("sendPhoto", json!({"chat_id": a, "photo": p, "caption": text, "parse_mode": "HTML", "reply_markup": kb})).await,
                None => self.send(*a, text, Some(kb.clone())).await,
            };
            if let Some(mid) = r.as_ref().and_then(|m| m["message_id"].as_i64()) {
                copies.push((*a, mid, photo.is_some(), text.to_string()));
            }
        }
        self.order_msgs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(oid, copies);
    }

    /// Writes an order's decision under every admin's copy of it (and the copy that was tapped, e.g. in the open
    /// orders list); with no buttons, so it cannot be tapped again
    async fn mark_order(&self, oid: i64, q: &Value, note: &str) {
        let mut list = self
            .order_msgs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&oid)
            .cloned()
            .unwrap_or_default();
        let msg = &q["message"];
        let (chat, mid) = (
            msg["chat"]["id"].as_i64().unwrap_or(0),
            msg["message_id"].as_i64().unwrap_or(0),
        );
        if mid > 0 && !list.iter().any(|c| c.0 == chat && c.1 == mid) {
            let photo = msg["photo"].is_array();
            let text = esc(msg[if photo { "caption" } else { "text" }]
                .as_str()
                .unwrap_or(""));
            list.push((chat, mid, photo, text));
        }
        for (chat, mid, photo, text) in list {
            let body = format!("{}\n\n{}", text, note);
            if photo {
                self.call("editMessageCaption", json!({"chat_id": chat, "message_id": mid, "caption": body, "parse_mode": "HTML"})).await;
            } else {
                self.call("editMessageText", json!({"chat_id": chat, "message_id": mid, "text": body, "parse_mode": "HTML", "disable_web_page_preview": true})).await;
            }
        }
    }

    /// An alert to the bot's admins (the report bot uses this when it has no token of its own)
    pub(crate) async fn notify_admins_pub(&self, text: &str, kb: Option<Value>) {
        self.notify_admins(text, kb, None).await
    }

    async fn notify_admins(&self, text: &str, kb: Option<Value>, photo: Option<String>) {
        for a in &self.admins {
            match &photo {
                Some(p) => {
                    let mut body =
                        json!({"chat_id": a, "photo": p, "caption": text, "parse_mode": "HTML"});
                    if let Some(k) = kb.clone() {
                        body["reply_markup"] = k;
                    }
                    self.call("sendPhoto", body).await;
                }
                None => {
                    self.send(*a, text, kb.clone()).await;
                }
            }
        }
    }

    /// "Download the app": a button per phone type when the files are uploaded in the panel
    /// (the bot sends the file itself), else the download link of the settings.
    fn app_menu(&self, with_back: bool) -> (String, Kb) {
        let files = crate::apps::list(&self.app);
        let l = self.db().get("app_link");
        let mut rows: Kb = vec![];
        let text = if files.is_empty() {
            format!(
                "📱 <b>دانلود اپلیکیشن {}</b>\n\n{}\n\n{}",
                self.brand(),
                if l.is_empty() {
                    "▫️ فایل نصب به‌زودی اینجا قرار می‌گیرد.".to_string()
                } else {
                    ltr(&esc(&l))
                },
                self.tx("txt_app")
            )
        } else {
            let ver = files
                .iter()
                .map(|f| f.version.clone())
                .find(|v| !v.is_empty())
                .map(|v| format!(" · {}", ltr(&esc(&v))))
                .unwrap_or_default();
            let mut facts = vec![];
            for f in &files {
                let (title, hint) = crate::apps::title(&f.abi);
                facts.push(fact(title, hint));
                rows.push(vec![b(
                    &format!("⬇️ {} · {}", title, mb(f.size)),
                    &format!("apk:{}", f.abi),
                )]);
            }
            let t = page(
                &format!("📱 دانلود {}{}", self.brand(), ver),
                &[
                    &facts.join("\n"),
                    &self.tx("txt_app"),
                    "👇 نسخه‌ی خود را انتخاب کنید:",
                ],
            );
            t
        };
        if let Some(r) = self.guide_row() {
            rows.push(r);
        }
        if with_back {
            rows.push(vec![b(&self.bt("back"), "home")]);
        }
        (text, rows)
    }

    /// The "download the app" message in the customer's chat (from the mini app)
    pub(crate) async fn send_app_menu(&self, chat: i64) -> bool {
        let (t, rows) = self.app_menu(false);
        self.send(chat, &t, Some(ik(rows))).await.is_some()
    }

    /// Sends one install file: by Telegram's id when it was sent before, else uploaded from the panel
    /// (and its id kept, so the next customer gets it at once).
    async fn send_apk(&self, chat: i64, abi: &str) {
        let Some(f) = crate::apps::get_file(&self.app, abi) else {
            self.send(
                chat,
                "⚠️ <b>نسخه‌ی تازه‌ای آمده است</b>\n\n▫️ دوباره «📱 دانلود اپلیکیشن» را بزنید.",
                None,
            )
            .await;
            return;
        };
        let (title, _) = crate::apps::title(abi);
        let ver = if f.version.is_empty() {
            String::new()
        } else {
            format!(" {}", ltr(&esc(&f.version)))
        };
        let cap = format!(
            "📱 <b>{}{}</b>\n{} · {}\n\n{}",
            self.brand(),
            ver,
            title,
            mb(f.size),
            self.tx("txt_app")
        );
        if !f.tg.is_empty() && self.call("sendDocument", json!({"chat_id": chat, "document": f.tg, "caption": cap, "parse_mode": "HTML"})).await.is_some() {
            return;
        }
        if f.size > crate::apps::TG_MAX {
            let l = self.db().get("app_link");
            self.send(
                chat,
                &format!(
                    "📥 <b>دانلود از لینک</b>\n\n▫️ این فایل برای تلگرام بزرگ است.{}",
                    if l.is_empty() {
                        String::new()
                    } else {
                        format!("\n{}", ltr(&esc(&l)))
                    }
                ),
                None,
            )
            .await;
            return;
        }
        let Some(bytes) = crate::apps::read(&self.app, abi).await else {
            self.send(
                chat,
                "⚠️ <b>فایل فرستاده نشد</b>\n\n▫️ چند دقیقه‌ی دیگر دوباره امتحان کنید.",
                None,
            )
            .await;
            return;
        };
        self.best_effort(
            "sendChatAction",
            json!({"chat_id": chat, "action": "upload_document"}),
        )
        .await;
        let part = match reqwest::multipart::Part::bytes(bytes)
            .file_name(f.file_name())
            .mime_str(crate::apps::mime(abi))
        {
            Ok(p) => p,
            Err(e) => {
                eprintln!("bot: app file {}: {}", abi, e);
                self.send(
                    chat,
                    "⚠️ <b>فایل فرستاده نشد</b>\n\n▫️ چند دقیقه‌ی دیگر دوباره امتحان کنید.",
                    None,
                )
                .await;
                return;
            }
        };
        let form = reqwest::multipart::Form::new()
            .text("chat_id", chat.to_string())
            .text("caption", cap)
            .text("parse_mode", "HTML")
            .part("document", part);
        let r = self
            .http
            .post(format!("{}/bot{}/sendDocument", self.api, self.token))
            .multipart(form)
            .timeout(std::time::Duration::from_secs(600))
            .send()
            .await;
        let v: Value = match r {
            Ok(r) => r.json().await.unwrap_or(Value::Null),
            Err(_) => Value::Null,
        };
        match v["result"]["document"]["file_id"].as_str() {
            Some(id) => crate::apps::set_tg(&self.app, abi, id),
            None => {
                self.send(
                    chat,
                    "⚠️ <b>فایل فرستاده نشد</b>\n\n▫️ چند دقیقه‌ی دیگر دوباره امتحان کنید.",
                    None,
                )
                .await;
            }
        }
    }

    /// Sends a file; true when Telegram took it
    async fn send_doc(&self, chat: i64, bytes: Vec<u8>, name: &str, caption: &str) -> bool {
        // tried again as call_res does: Telegram's «too many requests» and its 5xx, and a connection that never started
        for i in 0..4u64 {
            let part = reqwest::multipart::Part::bytes(bytes.clone()).file_name(name.to_string());
            let form = reqwest::multipart::Form::new()
                .text("chat_id", chat.to_string())
                .text("caption", caption.to_string())
                .part("document", part);
            let wait = match self
                .http
                .post(format!("{}/bot{}/sendDocument", self.api, self.token))
                .multipart(form)
                .timeout(std::time::Duration::from_secs(600))
                .send()
                .await
            {
                Ok(r) => {
                    let status = r.status().as_u16() as i64;
                    let v = r.json::<Value>().await.unwrap_or(Value::Null);
                    if v["ok"].as_bool() == Some(true) {
                        return true;
                    }
                    match v["error_code"].as_i64().unwrap_or(status) {
                        429 => {
                            v["parameters"]["retry_after"]
                                .as_u64()
                                .unwrap_or(1)
                                .clamp(1, 30)
                                * 1000
                        }
                        500..=599 => 700 * (i + 1),
                        _ => return false,
                    }
                }
                Err(e) if e.is_connect() => 700 * (i + 1),
                Err(_) => return false,
            };
            if i < 3 {
                tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
            }
        }
        false
    }

    // ============================================================ کمکی‌های داده
    fn db(&self) -> &crate::db::Db {
        &self.app.db
    }

    fn plans(&self, only_active: bool) -> Vec<(Plan, bool)> {
        all_plans(self.db())
            .into_iter()
            .filter(|(p, a)| (*a && !p.custom) || !only_active)
            .collect()
    }

    fn plan(&self, id: i64) -> Option<Plan> {
        self.plans(false)
            .into_iter()
            .map(|x| x.0)
            .find(|p| p.id == id)
    }

    /// A plan that is on sale now. A button can carry any plan id (an old message, or a client that
    /// makes its own buttons): a plan the admin switched off must not be bought. `plan` stays for orders
    /// already placed.
    fn plan_on_sale(&self, id: i64) -> Option<Plan> {
        all_plans(self.db())
            .into_iter()
            .find(|(p, a)| p.id == id && (*a || p.custom))
            .map(|x| x.0)
            // the row of an earlier custom purchase is for sale only at today's price
            .filter(|p| {
                !p.custom
                    || crate::upgrade::target(&p.category).is_some()
                    || crate::shop::custom_good(
                        self.db(),
                        &p.service,
                        p.gb,
                        p.days,
                        p.conns,
                        p.toman,
                    )
            })
    }

    fn account_text(&self, u: &User) -> String {
        let left = if u.limit_gb > 0.0 {
            gb_fa((u.limit_gb - u.used_gb()).max(0.0))
        } else {
            "نامحدود".into()
        };
        let facts = [
            fact(
                "وضعیت",
                if u.active() {
                    "🟢 فعال"
                } else {
                    "🔴 غیرفعال"
                },
            ),
            fact("سرویس", &tier_name(u.tier())),
            fact("حجم باقی‌مانده", &left),
            fact("مصرف‌شده", &gb_fa(u.used_gb())),
            fact("زمان باقی‌مانده", &fa_digits(&left_text(u))),
            fact("انقضا", &expiry_text(u)),
            fact("دستگاه متصل", &ltr(&format!("{}/{}", u.online, u.max_conn))),
        ];
        page(
            &format!("👤 {}", esc(&u.username)),
            &[&facts.join("\n"), &self.keys_text(u)],
        )
    }

    /// What a customer connects with: the Kanki app's login code (VIP), the subscription link (V2Ray) or the page with
    /// every file (Amnezia and WireGuard). Each value is isolated left to right outside its `<code>`, so a tap copies the
    /// bare value; the copy buttons (`copy_rows`) do it too.
    fn keys_text(&self, u: &User) -> String {
        let mut parts: Vec<String> = vec![];
        let mut add = |title: &str, value: &str| {
            parts.push(format!(
                "{}\n{}",
                title,
                ltr(&format!("<code>{}</code>", esc(value)))
            ))
        };
        // 3.82: each tier only its own; an account from before keeps what 3.81 sent it
        if u.shows_code() {
            add("🔑 <b>کد ورود اپلیکیشن</b>", &u.sub_code());
        }
        let page = crate::api::account_link(&self.app, u);
        if u.shows_v2() {
            add("🔗 <b>لینک اشتراک</b>", &page);
        } else if u.shows_wg() && page.starts_with("http") {
            add("🔗 <b>صفحه‌ی کانفیگ‌ها</b>", &page);
        }
        parts.join("\n\n")
    }

    /// 3.82: the Kanki app's downloads for Android and Windows (the files sent by the bot, else the admin's links)
    fn app_dl_rows(&self) -> Kb {
        let mut rows: Kb = vec![];
        if let Some((target, size)) = self.app_dl_target("a") {
            rows.push(vec![b(
                &size
                    .map(|n| format!("🤖 اندروید · {}", mb(n)))
                    .unwrap_or_else(|| "🤖 دانلود اندروید".into()),
                &target,
            )]);
        }
        if let Some((target, size)) = self.app_dl_target("w") {
            rows.push(vec![b(
                &size
                    .map(|n| format!("💻 ویندوز · {}", mb(n)))
                    .unwrap_or_else(|| "💻 دانلود ویندوز".into()),
                &target,
            )]);
        }
        rows
    }

    /// Where the Kanki app's download for `os` ("a" Android, "w" Windows) goes: the file sent to the bot (with its
    /// size), else the admin's https link; None when there is neither
    fn app_dl_target(&self, os: &str) -> Option<(String, Option<u64>)> {
        if os == "w" {
            if let Some(f) = crate::apps::get_file(&self.app, "windows") {
                return Some(("apk:windows".into(), Some(f.size)));
            }
            return https_link(&self.db().get("win_link")).map(|l| (format!("url:{}", l), None));
        }
        let phones = crate::apps::phones(&self.app);
        if let Some(f) = phones
            .iter()
            .find(|f| f.abi == "arm64-v8a")
            .or_else(|| phones.first())
        {
            return Some((format!("apk:{}", f.abi), Some(f.size)));
        }
        https_link(&self.db().get("app_link")).map(|l| (format!("url:{}", l), None))
    }

    /// The one-tap copy buttons under a delivery or the service details (Bot API `copy_text`), as for the tier
    fn copy_rows(&self, u: &User) -> Kb {
        let mut row: Vec<(String, String)> = vec![];
        if u.shows_code() {
            row.push(b("📋 کپی کد ورود", &format!("copy:{}", u.sub_code())));
        }
        if u.shows_v2() {
            row.push(b(
                "📋 کپی لینک اشتراک",
                &format!("copy:{}", crate::api::account_link(&self.app, u)),
            ));
        }
        let mut rows: Kb = row.into_iter().map(|x| vec![x]).collect();
        // 3.82: a strict PRO account gets the AmneziaVPN backup; a strict VIP the app's downloads (no link at all)
        if (u.strict || u.combo_trial()) && u.shows_wg() {
            rows.push(vec![b(&self.bt("amz"), &format!("amz:{}", u.id))]);
        }
        if u.strict && u.shows_code() {
            rows.append(&mut self.app_dl_rows());
        }
        rows
    }

    /// The button to the account's own page (hashed link, the code is not in it), when the panel has an address
    fn account_btn(&self, u: &User) -> Option<(String, String)> {
        let origin = crate::api::sub_origin(&self.app);
        // (4.2: a Kanki VPN account has no page)
        let has = u.shows_v2() || u.shows_wg();
        (has && (origin.starts_with("https://") || origin.starts_with("http://"))).then(|| {
            b(
                "🌐 صفحه‌ی اشتراک",
                &format!("url:{}", crate::api::account_link(&self.app, u)),
            )
        })
    }

    /// The support chat's link (`@id` or a t.me / https link), if any
    fn support_link(&self) -> Option<String> {
        let sup = self.db().get("support").trim().to_string();
        if let Some(id) = sup.strip_prefix('@').filter(|id| {
            !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        }) {
            Some(format!("https://t.me/{}", id))
        } else if sup.starts_with("https://") {
            Some(sup)
        } else {
            None
        }
    }

    /// The message after a purchase or renewal: plan and end date, the code and link in a collapsible box, the
    /// one-tap copy buttons, then the device chooser, the account page, the mini app, a tutorial and support.
    /// A VIP account (the Kanki app, code only) gets its own short keyboard (`vip_delivery_kb`).
    fn delivery(&self, head: &str, u: &User, plan: &str) -> (String, Value) {
        let mut facts = vec![];
        if !plan.trim().is_empty() {
            facts.push(fact("پلن", &esc(&fa_digits(plan))));
        }
        facts.push(fact("سرویس", &tier_name(u.tier())));
        facts.push(fact("انقضا", &expiry_text(u)));
        let facts = facts.join("\n");
        let keys = self.keys_text(u);
        if u.shows_code() {
            let t = [
                head,
                &facts,
                &keys,
                "👇 برنامه را نصب کنید و کد را وارد کنید:",
            ]
            .join("\n\n");
            return (t, ik(self.vip_delivery_kb(u)));
        }
        let t = [head, &facts, &keys, "👇 دستگاه خود را انتخاب کنید:"].join("\n\n");
        let mut rows: Kb = self.copy_rows(u);
        rows.push(self.how_devices_kb(u.id));
        let mut mid: Vec<(String, String)> = vec![];
        if let Some(a) = self.account_btn(u) {
            mid.push(a);
        }
        let mini = crate::miniapp::url(&self.app);
        if mini.starts_with("https://") {
            mid.push(b("👤 مدیریت اشتراک", &format!("webapp:miniapp:{}", mini)));
        }
        if !mid.is_empty() {
            rows.push(mid);
        }
        // the video tutorial (a general one, not pinned to one app and device) beside support
        let mut last: Vec<(String, String)> = vec![];
        if self
            .guides()
            .iter()
            .any(|g| g["for"].as_array().map(|a| a.is_empty()).unwrap_or(true))
        {
            last.push(b(&self.bt("guide_acc"), "guide1"));
        }
        last.push(b(
            &self.bt("support"),
            &self
                .support_link()
                .map(|l| format!("url:{}", l))
                .unwrap_or_else(|| "support".into()),
        ));
        rows.push(last);
        (t, ik(rows))
    }

    /// 3.83: the VIP delivery / renewal keyboard, short: the app code, the app for Android and Windows side by side,
    /// subscription management and support side by side (no device chooser, iPhone, account page or tutorial; those
    /// stay in the main menu). The order's «back to the app» row is added by the caller when the purchase came from it.
    fn vip_delivery_kb(&self, u: &User) -> Kb {
        let mut rows: Kb = vec![vec![b("📋 کپی کد ورود", &format!("copy:{}", u.sub_code()))]];
        let dl: Vec<(String, String)> = [("a", "🤖 دانلود اندروید"), ("w", "💻 دانلود ویندوز")]
            .iter()
            .filter_map(|(os, label)| self.app_dl_target(os).map(|(target, _)| b(label, &target)))
            .collect();
        if !dl.is_empty() {
            rows.push(dl);
        }
        let mut manage: Vec<(String, String)> = vec![];
        let mini = crate::miniapp::url(&self.app);
        if mini.starts_with("https://") {
            manage.push(b("👤 مدیریت اشتراک", &format!("webapp:miniapp:{}", mini)));
        }
        manage.push(b(
            &self.bt("support"),
            &self
                .support_link()
                .map(|l| format!("url:{}", l))
                .unwrap_or_else(|| "support".into()),
        ));
        rows.push(manage);
        rows
    }

    /// The trial's message: what it is, what to copy (as for its tier), the device guide and the account page
    fn trial_delivery(&self, u: &User, mb: i64, hours: i64) -> (String, Value) {
        let facts = [
            fact("حجم", &format!("{} مگابایت", mb)),
            fact("اعتبار", &format!("{} ساعت", hours)),
            fact("نام اشتراک", &esc(&u.username)),
        ]
        .join("\n");
        let t = [
            self.tx("txt_trial_ready").as_str(),
            &facts,
            &self.keys_text(u),
            "👇 دستگاه خود را انتخاب کنید:",
        ]
        .join("\n\n");
        let mut rows: Kb = self.copy_rows(u);
        rows.push(self.how_devices_kb(u.id));
        if let Some(a) = self.account_btn(u) {
            rows.push(vec![a]);
        }
        (t, ik(rows))
    }

    // ============================================================ the connection guide: device, then app

    /// The protocols an account really has on its servers (direct or through a tunnel)
    fn protos_of(&self, u: &User) -> Vec<&'static str> {
        let mut have: Vec<&'static str> = vec![];
        for n in crate::api::user_nodes(&self.app, u) {
            for p in crate::api::node_protos(&self.app, u, &n)
                .into_iter()
                .chain(crate::api::twin_protos(&self.app, u, &n))
            {
                if !have.contains(&p) {
                    have.push(p);
                }
            }
        }
        have
    }

    /// The apps offered on a device for this account, in the order shown (the first is the recommended one)
    fn how_apps(&self, u: &User, os: &str) -> Vec<&'static str> {
        let have = self.protos_of(u);
        let wg = have.contains(&"wireguard") || have.contains(&"amneziawg");
        let v2 = u.tier() == crate::access::Tier::Basic;
        let links = u.shows_v2() && (v2 || crate::api::links_text(&self.app, u).is_some());
        let kanki = u.shows_code()
            && match os {
                "a" => {
                    !crate::apps::phones(&self.app).is_empty()
                        || https_link(&self.db().get("app_link")).is_some()
                }
                "w" => {
                    crate::apps::get_file(&self.app, "windows").is_some()
                        || https_link(&self.db().get("win_link")).is_some()
                }
                _ => false,
            };
        // AmneziaVPN holds WireGuard, AmneziaWG and the Xray links (not Hysteria2): one backup file
        let amz = u.shows_wg()
            && (wg
                || crate::xray::panel::user_links(&self.app, u)
                    .iter()
                    .any(|(_, l)| crate::amnezia::server(l, "").is_some()));
        // in the order most customers use: a V2Ray app first, then AmneziaVPN, the Kanki app, WireGuard
        let mut v: Vec<&'static str> = vec![];
        if links {
            v.push("v");
        }
        if amz {
            v.push("z");
        }
        if kanki {
            v.push("k");
        }
        if have.contains(&"wireguard") && u.shows_wg() {
            v.push("g");
        }
        // the apps of the account's tier first, in the tier's order (3.66); the rest keep theirs
        let fit = tier_apps(u.tier());
        v.sort_by_key(|a| fit.iter().position(|f| f == a).unwrap_or(fit.len()));
        v
    }

    /// The device menu: which app to connect with, each said in one line, the recommended one first
    fn how_device(&self, u: &User, os: &str) -> (String, Kb) {
        let apps = self.how_apps(u, os);
        let dev = match os {
            "i" => "🍏 آیفون",
            "w" => "💻 ویندوز",
            _ => "🤖 اندروید",
        };
        let facts = [
            fact("اشتراک", &esc(&u.username)),
            fact("سرویس", &tier_name(u.tier())),
        ]
        .join("\n");
        let t = page(
            dev,
            &[
                &facts,
                if apps.is_empty() {
                    "⚠️ برای این دستگاه برنامه‌ای نیست؛ دستگاه دیگری را انتخاب کنید."
                } else {
                    "👇 برنامه‌ی خود را انتخاب کنید:"
                },
            ],
        );
        // the first one is the recommended one of the tier
        let fit = tier_apps(u.tier());
        let mut rows: Kb = vec![];
        for (i, a) in apps.iter().enumerate() {
            let name = how_app_name(a, os).replace("کانکی", &self.brand());
            let first = i == 0 && fit.contains(a) && apps.len() > 1;
            rows.push(vec![b(
                &format!(
                    "{} {}{}",
                    app_icon(a),
                    name,
                    if first { " · پیشنهادی" } else { "" }
                ),
                &format!("@{}@hw:{}:{}:{}", GREEN, u.id, os, a),
            )]);
        }
        rows.push(vec![b("🔄 تغییر دستگاه", &format!("hw:{}", u.id))]);
        (t, rows)
    }

    /// The device chooser (under the delivery and the account)
    fn how_devices_kb(&self, id: i64) -> Vec<(String, String)> {
        vec![
            b("🤖 اندروید", &format!("hw:{}:a", id)),
            b("🍏 آیفون", &format!("hw:{}:i", id)),
            b("💻 ویندوز", &format!("hw:{}:w", id)),
        ]
    }

    /// One app on one device: where to get it, the steps, what to put in it (the file, the code or the link), and the
    /// admin's video tutorials pinned to it
    async fn how_app(&self, chat: i64, qid: &str, u: &User, os: &str, app: &str) {
        if !self.how_apps(u, os).contains(&app) {
            return self
                .answer(qid, "این برنامه برای سرویس شما نیست.", true)
                .await;
        }
        let name = how_app_name(app, os);
        let back = vec![b("🔄 برنامه‌ی دیگر", &format!("hw:{}:{}", u.id, os))];
        let store = |label: &str, url: &str| vec![b(label, &format!("url:{}", url))];
        match app {
            "k" => {
                let mut rows: Kb = vec![];
                let get = if os == "w" {
                    // the Windows file sent to the bot, else the download link
                    match crate::apps::get_file(&self.app, "windows") {
                        Some(f) => rows.push(vec![b(
                            &format!("⬇️ {} ویندوز · {}", self.brand(), mb(f.size)),
                            "apk:windows",
                        )]),
                        None => rows.push(store(
                            &format!("⬇️ دانلود {} برای ویندوز", self.brand()),
                            self.db().get("win_link").trim(),
                        )),
                    }
                    "1️⃣ برنامه را دانلود و نصب کنید"
                } else {
                    let files = crate::apps::phones(&self.app);
                    if files.is_empty() {
                        rows.push(store(
                            &format!("⬇️ دانلود اپلیکیشن {}", self.brand()),
                            self.db().get("app_link").trim(),
                        ));
                    }
                    for f in &files {
                        let (title, _) = crate::apps::title(&f.abi);
                        rows.push(vec![b(
                            &format!("⬇️ {} · {}", title, mb(f.size)),
                            &format!("apk:{}", f.abi),
                        )]);
                    }
                    "1️⃣ نسخه‌ی «64 بیتی» را دانلود و نصب کنید"
                };
                rows.insert(
                    0,
                    vec![b("📋 کپی کد ورود", &format!("copy:{}", u.sub_code()))],
                );
                rows.push(back);
                self.send(
                    chat,
                    &page(
                        &format!("📱 اپلیکیشن {}", self.brand()),
                        &[
                            &format!("{}\n2️⃣ کد زیر را وارد کنید\n3️⃣ دکمه‌ی اتصال را بزنید", get),
                            &format!(
                                "🔑 <b>کد ورود</b>\n{}",
                                ltr(&format!("<code>{}</code>", esc(&u.sub_code())))
                            ),
                        ],
                    ),
                    Some(ik(rows)),
                )
                .await;
            }
            "z" => {
                let (url, store_btn) = match os {
                    "i" => (
                        "https://apps.apple.com/app/amneziavpn/id1600529900",
                        "⬇️ دانلود از App Store",
                    ),
                    "w" => (
                        "https://github.com/amnezia-vpn/amnezia-client/releases/latest",
                        "⬇️ دانلود از GitHub",
                    ),
                    _ => (AMNEZIA_PLAY, "⬇️ دانلود از Google Play"),
                };
                let save = if os == "i" {
                    " (<code>Save to Files</code>)"
                } else {
                    ""
                };
                self.send(chat, &format!("🛡️ <b>AmneziaVPN</b>\n\n1️⃣ برنامه را نصب کنید\n2️⃣ فایل پیام بعدی را ذخیره کنید{}\n3️⃣ در برنامه: <code>Settings › Backup › Restore from backup</code>\n4️⃣ یک سرور انتخاب کنید و وصل شوید\n\n⚠️ سرورهای قبلی برنامه پاک می‌شوند.", save),
                    Some(ik(vec![store(store_btn, url), back]))).await;
                self.send_amnezia(chat, qid, u, os).await;
            }
            "v" => {
                let link = crate::api::account_link(&self.app, u);
                let (steps, mut rows): (&str, Kb) = match os {
                    "i" => ("1️⃣ برنامه را نصب کنید\n2️⃣ لینک اشتراک را کپی کنید\n3️⃣ در برنامه: <code>Configs › ➕ › Add subscription</code>\n4️⃣ یک سرور انتخاب کنید و وصل شوید",
                        vec![store("⬇️ دانلود V2Box", "https://apps.apple.com/app/v2box-v2ray-client/id6446814690")]),
                    "w" => ("1️⃣ برنامه را دانلود کنید و از حالت فشرده درآورید\n2️⃣ لینک اشتراک را کپی کنید\n3️⃣ در برنامه: <code>Subscription group › Settings › Add</code>\n4️⃣ <code>Update subscription</code> و بعد <code>Set system proxy</code>",
                        vec![store("⬇️ دانلود v2rayN", "https://github.com/2dust/v2rayN/releases/latest")]),
                    _ => ("1️⃣ برنامه را نصب کنید\n2️⃣ لینک اشتراک را کپی کنید\n3️⃣ در برنامه: <code>➕ › Import config from Clipboard</code>\n4️⃣ از منوی <b>⋮</b>: <code>Update subscription</code>\n5️⃣ یک سرور انتخاب کنید و وصل شوید",
                        vec![vec![b("⬇️ v2rayNG (64 بیتی)", &format!("url:{}", V2RAYNG_ARM64)), b("⬇️ همه‌ی گوشی‌ها", &format!("url:{}", V2RAYNG_UNIVERSAL))]]),
                };
                rows.insert(0, vec![b("📋 کپی لینک اشتراک", &format!("copy:{}", link))]);
                rows.push(back);
                self.send(
                    chat,
                    &page(
                        &format!("🚀 {}", name),
                        &[
                            steps,
                            &format!(
                                "🔗 <b>لینک اشتراک</b>\n{}",
                                ltr(&format!("<code>{}</code>", esc(&link)))
                            ),
                        ],
                    ),
                    Some(ik(rows)),
                )
                .await;
            }
            "g" => {
                let url = match os {
                    "i" => "https://apps.apple.com/app/wireguard/id1441195209",
                    "w" => "https://www.wireguard.com/install/",
                    _ => "https://play.google.com/store/apps/details?id=com.wireguard.android",
                };
                let add = if os == "w" {
                    "Import tunnel(s) from file"
                } else if os == "i" {
                    "➕ › Create from file or archive"
                } else {
                    "➕ › Import from file or archive"
                };
                self.send(chat, &format!("🔐 <b>WireGuard</b>\n\n1️⃣ برنامه را نصب کنید\n2️⃣ فایل‌های پیام بعدی را ذخیره کنید\n3️⃣ در برنامه: <code>{}</code>\n4️⃣ کلید کنار نام سرور را روشن کنید", add),
                    Some(ik(vec![store("⬇️ دانلود WireGuard", url), back]))).await;
                self.send_configs_n(chat, qid, u, "w", false).await;
            }
            _ => {}
        }
        // the admin's tutorials for this app on this device (Bot › tutorials › «📌 where it shows»)
        let target = format!("{}:{}", app, os);
        for g in self.guides().iter().filter(|g| {
            g["for"]
                .as_array()
                .map(|a| a.iter().any(|x| x.as_str() == Some(target.as_str())))
                .unwrap_or(false)
        }) {
            self.send_guide(chat, g).await;
        }
    }

    /// What the customer gets after a purchase / trial / "my service": the account plus a hint about the config buttons.
    fn account_msg(&self, u: &User) -> String {
        format!("{}\n\n{}", self.account_text(u), self.tx("txt_cfg"))
    }

    /// Buttons that send the config files, in a fixed order, followed by `extra` rows.
    fn acct_kb(&self, u: &User, mut extra: Kb) -> Value {
        let have = self.protos_of(u);
        // green: copy, renew and upgrade
        let mut rows: Kb = self.copy_rows(u);
        let mut go = vec![b(&self.bt("renew_this"), &format!("rnw:{}", u.id))];
        // 3.78: a BASIC / PRO account can go up a tier with a trade-in credit (same code, a fresh full period)
        if crate::upgrade::refusal(u).is_none() && self.db().on("sales_on") {
            go.push(b(UPGRADE_BTN, &format!("upg:{}", u.id)));
        }
        rows.push(go);
        // blue: the guide by device, the files, the pages
        rows.push(self.how_devices_kb(u.id));
        // every WireGuard / AmneziaWG config and Xray link in one AmneziaVPN restore file (PRO)
        let amz = u.shows_wg()
            && !(u.strict || u.combo_trial())
            && (have.contains(&"wireguard")
                || have.contains(&"amneziawg")
                || crate::xray::panel::user_links(&self.app, u)
                    .iter()
                    .any(|(_, l)| crate::amnezia::server(l, "").is_some()));
        if amz {
            rows.push(vec![b(&self.bt("amz"), &format!("amz:{}", u.id))]);
        }
        let files: Vec<(String, String)> = [("wireguard", "w"), ("amneziawg", "a")]
            .iter()
            .filter(|(p, _)| u.shows_wg() && have.contains(p))
            .map(|(_, c)| {
                b(
                    &self.bt(&format!("cfg_{}", c)),
                    &format!("cfg:{}:{}", u.id, c),
                )
            })
            .collect();
        if !files.is_empty() {
            rows.push(files);
        }
        let mut pages: Vec<(String, String)> = vec![];
        // the mini app: the account and its configs in one page (Telegram opens only https)
        let mini = crate::miniapp::url(&self.app);
        if mini.starts_with("https://") {
            pages.push(b(&self.bt("miniapp"), &format!("webapp:miniapp:{}", mini)));
        }
        pages.extend(self.account_btn(u));
        if !pages.is_empty() {
            rows.push(pages);
        }
        // the app's install files (sent as a new message, so this account message stays) and the video tutorial
        let mut more: Vec<(String, String)> = vec![];
        if !crate::apps::phones(&self.app).is_empty() && u.shows_code() && !u.strict {
            more.push(b(&self.bt("app"), "app2"));
        }
        more.extend(self.guide_row().into_iter().flatten());
        if !more.is_empty() {
            rows.push(more);
        }
        rows.append(&mut extra);
        ik(rows)
    }

    /// Sends the config(s) of one protocol: first a short "which app and how" guide, then a file per server
    /// (Hysteria2 as a copyable link). True when the customer got at least one config.
    pub(crate) async fn send_configs(&self, chat: i64, qid: &str, u: &User, code: &str) -> bool {
        self.send_configs_n(chat, qid, u, code, true).await
    }

    /// The same, with its "which app and how" text or without it (the connection guide says it itself)
    async fn send_configs_n(&self, chat: i64, qid: &str, u: &User, code: &str, help: bool) -> bool {
        if !self.may_deliver(chat, qid, u, code).await {
            return false;
        }
        // "w:TR": only the servers of one country (the mini app's servers tab)
        // "?" = the servers whose country is not known yet (the mini app shows them by name)
        let (code, cc) = match code.split_once(':') {
            Some((c, k)) => (c, Some(k.trim().to_uppercase().replace('?', ""))),
            None => (code, None),
        };
        if code == "l" {
            return self.send_links(chat, qid, u).await;
        }
        if code == "v" {
            return self.send_v2_sub(chat, u).await;
        }
        let (proto, title) = match code {
            "w" => ("wireguard", "WireGuard"),
            "a" => ("amneziawg", "AmneziaWG"),
            _ => ("hysteria2", "Hysteria2"),
        };
        // each server's direct config, then its copy through the tunnel (WireGuard only that one)
        let mut list: Vec<(crate::db::Node, bool)> = vec![];
        for n in crate::api::user_nodes(&self.app, u) {
            if cc
                .as_ref()
                .map(|c| crate::exitgeo::cc(&self.app, &n.id).to_uppercase() != *c)
                .unwrap_or(false)
            {
                continue;
            }
            if crate::api::node_protos(&self.app, u, &n).contains(&proto) {
                list.push((n.clone(), false));
            }
            if crate::api::twin_protos(&self.app, u, &n).contains(&proto) {
                list.push((n, true));
            }
        }
        list.truncate(8);
        if list.is_empty() {
            self.answer(qid, "این پروتکل برای سرویس شما فعال نیست.", true)
                .await;
            return false;
        }
        if help {
            self.send(chat, &cfg_help(code), None).await;
        }
        let mut sent = false;
        for (n, tunnel) in list {
            let Some((name, text)) = crate::api::bot_config(&self.app, u, &n, proto, tunnel).await
            else {
                continue;
            };
            let server = if tunnel {
                crate::api::twin_name(&self.app, &n)
            } else {
                n.name.clone()
            };
            if proto == "hysteria2" {
                sent |= self
                    .send(
                        chat,
                        &format!(
                            "📥 <b>{} · {}</b>\n\n<blockquote expandable>{}</blockquote>",
                            title,
                            esc(&server),
                            ltr(&format!("<code>{}</code>", esc(text.trim())))
                        ),
                        None,
                    )
                    .await
                    .is_some();
            } else {
                let cap = format!(
                    "📥 <b>{}</b>\n\n▫️ برنامه: <b>{}</b>\n▫️ نام: <b>{}</b>",
                    esc(&server),
                    title,
                    esc(name.trim_end_matches(".conf"))
                );
                sent |= self.send_doc(chat, text.into_bytes(), &name, &cap).await;
            }
        }
        sent
    }

    /// The V2Ray subscription link of an account with how to add it: one link brings every Xray and Hysteria2
    /// config into v2rayNG / V2Box / Hiddify / v2rayN, and keeps them up to date
    pub(crate) async fn send_v2_sub(&self, chat: i64, u: &User) -> bool {
        if !self.may_deliver(chat, "", u, "v").await {
            return false;
        }
        let link = crate::api::account_link(&self.app, u);
        let t = page(
            "🔗 لینک اشتراک",
            &[
                &ltr(&format!("<code>{}</code>", esc(&link))),
                "▫️ همه‌ی سرورها با همین لینک اضافه می‌شوند\n▫️ در برنامه: <code>Import from Clipboard</code>",
            ],
        );
        self.send(
            chat,
            &t,
            Some(ik(vec![
                vec![b("📋 کپی لینک اشتراک", &format!("copy:{}", link))],
                self.how_devices_kb(u.id),
            ])),
        )
        .await
        .is_some()
    }

    /// The subscription link and every Hysteria2 and Xray link of an account: a .txt file, and the same text to copy
    /// when it fits in one message. The first line is the subscription, so the app keeps the configs up to date.
    /// May `code` of account `u` go to `chat`? Refused (with an alert on the tap, or a message) when it may not
    async fn may_deliver(&self, chat: i64, qid: &str, u: &User, code: &str) -> bool {
        if delivers(u, code, self.admin(chat)) {
            return true;
        }
        let why = if !u.active() {
            "⛔ این اشتراک فعال نیست.\nاول آن را تمدید کنید."
        } else {
            "این نوع کانفیگ جزو سرویس شما نیست."
        };
        if qid.is_empty() {
            self.send(chat, why, None).await;
        } else {
            self.answer(qid, why, true).await;
        }
        false
    }

    pub(crate) async fn send_links(&self, chat: i64, qid: &str, u: &User) -> bool {
        if !self.may_deliver(chat, qid, u, "l").await {
            return false;
        }
        let Some(text) = crate::api::links_text(&self.app, u) else {
            self.answer(qid, "برای سرویس شما کانفیگی فعال نیست.", true)
                .await;
            return false;
        };
        let n = text.lines().count().saturating_sub(1);
        let cap = page(
            "📄 همه‌ی کانفیگ‌ها",
            &[
                &fact("تعداد", &n.to_string()),
                "▫️ در برنامه: <code>➕ › Import from file</code>",
            ],
        );
        let file = self
            .send_doc(
                chat,
                text.clone().into_bytes(),
                &format!("{}-links.txt", u.username),
                &cap,
            )
            .await;
        let msg = format!("🔗 <b>لینک اشتراک</b>\n{}\n\n📋 <b>کانفیگ‌ها</b>\n<blockquote expandable><code>{}</code></blockquote>",
            ltr(&format!("<code>{}</code>", esc(&crate::api::account_link(&self.app, u)))), esc(text.trim()));
        // Telegram's limit is 4096 characters; a longer list goes only as the file
        let text_sent = if msg.chars().count() <= 4000 {
            self.send(chat, &msg, None).await
        } else {
            self.send(
                chat,
                &format!(
                    "🔗 <b>لینک اشتراک</b>\n{}",
                    ltr(&format!(
                        "<code>{}</code>",
                        esc(&crate::api::account_link(&self.app, u))
                    ))
                ),
                None,
            )
            .await
        };
        file || text_sent.is_some()
    }

    /// The AmneziaVPN backup of an account for one platform (i, a, w), with how to restore it.
    /// True when the customer got the file.
    pub(crate) async fn send_amnezia(&self, chat: i64, qid: &str, u: &User, code: &str) -> bool {
        if !self.may_deliver(chat, qid, u, "amz").await {
            return false;
        }
        let Some(plat) = crate::amnezia::platform(code) else {
            return false;
        };
        let cfgs = crate::api::amnezia_configs(&self.app, u).await;
        let Some(body) = crate::amnezia::backup(&cfgs, plat) else {
            self.answer(qid, "برای سرویس شما بکاپ AmneziaVPN فعال نیست.", true)
                .await;
            return false;
        };
        self.send_amnezia_file(chat, u, &cfgs, body).await
    }

    /// The AmneziaVPN backup `body` (made from `cfgs`) with its install steps
    pub(crate) async fn send_amnezia_file(
        &self,
        chat: i64,
        u: &User,
        cfgs: &[(String, String)],
        body: String,
    ) -> bool {
        // the servers in the file, in its order (straight AmneziaWG, through Iran, WireGuard, Xray), with their flags
        let mut list = String::new();
        for (i, (name, _)) in cfgs.iter().enumerate() {
            let line = format!("▫️ {}\n", esc(name));
            // Telegram's caption is at most 1024 characters: the steps below matter more than a long list
            if list.chars().count() + line.chars().count() > 420 {
                list.push_str(&format!("… و {} سرور دیگر\n", cfgs.len() - i));
                break;
            }
            list.push_str(&line);
        }
        let cap = format!(
            "📦 <b>بکاپ AmneziaVPN</b>\n\n{}\n1️⃣ این فایل را ذخیره کنید\n2️⃣ در برنامه: <code>Settings › Backup › Restore from backup</code>\n3️⃣ یک سرور انتخاب کنید و وصل شوید\n\n⚠️ سرورهای قبلی برنامه پاک می‌شوند.",
            list
        );
        self.send_doc(
            chat,
            body.into_bytes(),
            &crate::amnezia::file_name(&u.username),
            &cap,
        )
        .await
    }

    /// The `countries` least-loaded servers (0 = every server, the normal case).
    fn pick_nodes(&self, countries: i64) -> String {
        if countries <= 0 {
            return String::new();
        }
        // every user read once, not once per server
        let users = self.db().users();
        let mut ns: Vec<(String, usize)> = self
            .db()
            .nodes()
            .into_iter()
            .filter(|n| n.enabled && !n.drain && !n.maint)
            .map(|n| {
                let load = users.iter().filter(|u| u.on(&n)).count();
                (n.id, load)
            })
            .collect();
        if (ns.len() as i64) <= countries {
            return String::new();
        }
        ns.sort_by_key(|x| x.1);
        ns.into_iter()
            .take(countries as usize)
            .map(|x| x.0)
            .collect::<Vec<_>>()
            .join(",")
    }

    /// The config name for a customer: the name they chose, else the English letters and digits of their
    /// Telegram name, else of their @username. None = ask them (see `Wait::CfgName`).
    fn cfg_name_for(&self, tg: i64) -> Option<String> {
        let r: Option<(String, String, String, String)> = self.db().with(|c| c.query_row(
            "SELECT COALESCE(cfg_name,''), COALESCE(name,''), COALESCE(lname,''), COALESCE(uname,'') FROM bot_users WHERE tg_id=?1",
            [tg], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).ok());
        let (chosen, first, last, uname) = r?;
        if valid_cfg_name(&chosen) {
            return Some(chosen);
        }
        cfg_name_from(&format!("{}{}", first, last)).or_else(|| cfg_name_from(&uname))
    }

    #[cfg(test)]
    fn create_account(
        &self,
        tg: i64,
        gb: f64,
        days: i64,
        conns: i64,
        notes: &str,
    ) -> Result<User, String> {
        self.create_account_n(tg, gb, days, conns, notes, 0)
    }

    #[cfg(test)]
    fn create_account_n(
        &self,
        tg: i64,
        gb: f64,
        days: i64,
        conns: i64,
        notes: &str,
        countries: i64,
    ) -> Result<User, String> {
        self.create_account_svc(tg, gb, days, conns, notes, countries, "vip")
    }

    /// A new account for a plan of `service` ("vip": every protocol; "v2ray": only the v2ray subscription)
    #[allow(clippy::too_many_arguments)]
    #[cfg(test)]
    fn create_account_svc(
        &self,
        tg: i64,
        gb: f64,
        days: i64,
        conns: i64,
        notes: &str,
        countries: i64,
        service: &str,
    ) -> Result<User, String> {
        // the customer's own name (mahtab87; mahtab872 … when taken); USER<n> only when there is no usable name.
        // The number (id) is always the lowest free one, so a deleted trial's number goes to the next customer.
        let name = match self.cfg_name_for(tg) {
            Some(n) => format!("pick:{}", n),
            None if notes == "trial" => "auto-test".to_string(),
            None => "auto".to_string(),
        };
        let nodes = self.pick_nodes(countries);
        let tier = crate::access::Tier::of_service(service);
        let protos = self.db().service_protocols(service);
        let made = self.db().create_users(|c| {
            let u =
                crate::db::txn::create_user(c, &name, gb, days, conns, &protos, &nodes, notes, tg)?;
            // the tier is the service bought, never read from the cores (VIP and a PRO from before 3.82 share them)
            c.execute(
                "UPDATE users SET tier=?1 WHERE id=?2",
                rusqlite::params![tier.as_str(), u.id],
            )
            .map_err(sqlerr)?;
            crate::db::txn::user(c, u.id).ok_or_else(|| "the new account is gone".to_string())
        });
        let u = made?;
        let a = self.app.clone();
        tokio::spawn(async move { sync::sync_all(&a).await });
        Ok(u)
    }

    fn home_kb(&self, uid: i64) -> Value {
        // what goes on (green), what is looked at (blue), who helps (red): a hidden button leaves no gap in its block
        let shown = |keys: &[&str]| -> Vec<(String, String)> {
            keys.iter()
                .filter(|k| !self.db().on(&format!("hide_{}", k)))
                .map(|k| b(&self.bt(k), k))
                .collect()
        };
        let mut rows: Kb = vec![];
        for (keys, cols) in HOME {
            rows.extend(grid(shown(keys), *cols));
        }
        if self.admin(uid) {
            rows.push(vec![b("⚙️ پنل مدیریت", "adm")]);
        }
        ik(rows)
    }

    /// This purchase as a campaign or a code judges it
    fn buy_of<'a>(&self, uid: i64, p: &'a Plan, pe: &'a Pending) -> crate::campaign::Buy<'a> {
        crate::campaign::Buy {
            tg: uid,
            kind: if pe.kind.is_empty() { "new" } else { &pe.kind },
            service: &p.service,
            toman: p.toman,
        }
    }

    /// What this buyer gets on this plan: the best one of a running campaign, their code (or the app's handover) and,
    /// on a new purchase, their first-purchase offer; and a campaign's extra volume. Never two reductions together,
    /// and none on an upgrade (its price is an invoice). What cannot be read is no deal: the plan's own price.
    fn deal(&self, uid: i64, p: &Plan, pe: &Pending) -> crate::campaign::Deal {
        let own = crate::campaign::Own {
            code: &pe.discount,
            code_pct: pe.percent,
            offer_pct: if pe.kind.is_empty() || pe.kind == "new" {
                self.offer(uid).0
            } else {
                0
            },
        };
        let b = self.buy_of(uid, p, pe);
        self.db()
            .with(|c| crate::campaign::deal_of(c, &b, &own, now()))
            .unwrap_or_else(|e| {
                eprintln!("bot: the deal of {} was not worked out: {}", uid, e);
                Default::default()
            })
    }

    /// The price of a plan for this buyer (toman, USD) and the deal it comes from
    fn price(&self, uid: i64, p: &Plan, pe: &Pending) -> (i64, f64, crate::campaign::Deal) {
        let d = self.deal(uid, p, pe);
        let f = (100 - d.pct.clamp(0, 100)) as f64 / 100.0;
        (
            ((p.toman as f64) * f).round() as i64,
            ((plan_usd(self.db(), p) * f) * 100.0).round() / 100.0,
            d,
        )
    }

    /// Has this customer ever got a paid order delivered?
    fn bought(&self, uid: i64) -> bool {
        self.db().with(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM orders WHERE tg_id=?1 AND status='done'",
                [uid],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
        }) > 0
    }

    /// The first-purchase offer of a customer who never bought: (percent, until); (0, 0) when none.
    /// An invited friend gets it on arrival, a finished trial gets it for two days.
    fn offer(&self, uid: i64) -> (i64, i64) {
        let (pct, until): (i64, i64) = self.db().with(|c| c.query_row(
            "SELECT COALESCE(offer_pct,0), COALESCE(offer_until,0) FROM bot_users WHERE tg_id=?1", [uid], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((0, 0)));
        if pct <= 0 || until <= now() || self.bought(uid) {
            return (0, 0);
        }
        (pct.clamp(1, 90), until)
    }

    /// The admin's app files page: each file the bot gives (type, version, size, date), and the upload button
    fn apps_view(&self) -> (String, Value) {
        let files = crate::apps::list(&self.app);
        let mut t = "📱 <b>فایل‌های اپ کانکی</b>\n\nفایل‌ها فقط در تلگرام نگه داشته می‌شوند و ربات با یک دکمه به کاربر می‌دهد (اندروید از «دانلود اپ»، ویندوز از راهنمای اتصال ویندوز). فایل تازه‌ی هر نوع جای قبلی را می‌گیرد.\n".to_string();
        let mut rows: Kb = vec![vec![b(
            "⬆️ فرستادن نسخه‌ی تازه (arm64 ← armv7 ← ویندوز)",
            "aup",
        )]];
        if files.is_empty() {
            t.push_str("\nهنوز فایلی نیست.");
        }
        for f in &files {
            let (title, _) = crate::apps::title(&f.abi);
            let d = fa_num(&crate::channel::fa_datetime(f.at).0);
            t.push_str(&format!(
                "\n• <b>{}</b>: {}{} · {} · {}{}",
                title,
                esc(&f.file_name()),
                if f.version.is_empty() {
                    String::new()
                } else {
                    format!(" · v{}", esc(&f.version))
                },
                mb(f.size),
                d,
                if f.tg_only { "" } else { " · روی سرور" }
            ));
            rows.push(vec![b(
                &format!("🗑 حذف {}", title),
                &format!("adel:{}", f.abi),
            )]);
        }
        rows.push(vec![b("⬅️ تنظیمات", "ag:s")]);
        (t, ik(rows))
    }

    /// For the mini app: the first-purchase discount this customer has now (0 = none)
    pub(crate) fn offer_pct(&self, uid: i64) -> i64 {
        self.offer(uid).0
    }

    /// Gives a customer a first-purchase offer (only a larger one replaces what they have)
    fn give_offer(&self, uid: i64, pct: i64, secs: i64) -> bool {
        if pct <= 0 || self.bought(uid) || self.offer(uid).0 >= pct {
            return false;
        }
        self.db()
            .exec(
                "UPDATE bot_users SET offer_pct=?1, offer_until=?2 WHERE tg_id=?3",
                &[&pct.clamp(1, 90), &(now() + secs), &uid],
            )
            .unwrap_or(0)
            == 1
    }

    /// Is this payment method offered for these prices? (the same test for the buttons and for the payment)
    fn method_ok(&self, method: &str, t: i64, u: f64) -> bool {
        let db = self.db();
        match method {
            "card" => db.on("card_on") && !db.get("card_number").is_empty() && t > 0,
            "zp" => db.on("zp_on") && !db.get("zp_merchant").is_empty() && t > 0,
            "np" => db.on("np_on") && !db.get("np_key").is_empty() && u > 0.0,
            "wallet" => db.on("wallet_on") && wallet_has_address(db) && u > 0.0,
            // priced from the toman price at today's rate; checked on the chain / by Telegram, never by hand
            "ton" => {
                db.on("ton_on")
                    && crate::pay::raw_address(&db.get("ton_address")).is_some()
                    && t > 0
            }
            "stars" => db.on("stars_on") && t > 0,
            _ => false,
        }
    }

    /// عضویت اجباری کانال (اگر تنظیم شده)
    async fn joined(&self, uid: i64) -> bool {
        let ch = self.db().get("channel");
        if ch.is_empty() || self.admin(uid) {
            return true;
        }
        // a member is not asked again for 10 minutes (every tap asked Telegram before); one who is not is asked each time
        if self
            .members
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&uid)
            .map(|t| *t > now())
            .unwrap_or(false)
        {
            return true;
        }
        let ok = match self
            .call("getChatMember", json!({"chat_id": ch, "user_id": uid}))
            .await
        {
            Some(v) => matches!(
                v["status"].as_str(),
                Some("member") | Some("administrator") | Some("creator")
            ),
            None => return true,
        };
        if ok {
            let mut m = self.members.lock().unwrap_or_else(|e| e.into_inner());
            if m.len() > 50_000 {
                let t = now();
                m.retain(|_, until| *until > t);
            }
            m.insert(uid, now() + 600);
        }
        ok
    }

    // ============================================================ حلقه‌ی اصلی
    pub async fn run(self: Arc<Self>) {
        kanki_plans_once(self.db());
        ux_once(self.db());
        // the bot's own username for invite links, asked once now (and kept)
        self.my_username().await;
        let me3 = self.clone();
        tokio::spawn(async move { me3.ton_watch().await });
        *running_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(self.clone());
        // the chat's menu button opens the mini app (an admin can switch it off: mini_menu = 0)
        let mini = crate::miniapp::url(&self.app);
        if mini.starts_with("https://") && self.db().get("mini_menu") != "0" {
            self.best_effort("setChatMenuButton", json!({"menu_button": {"type": "web_app", "text": MENU_NEW, "web_app": {"url": mini}}})).await;
        }
        // every chat that got an older menu button text gets the new one, once (a few per second, under Telegram's limit)
        // not while the panel is being moved (the new server sends it)
        if self.db().get("menu_text_v") != "2" && !crate::migrate::frozen() {
            self.db().set("menu_text_v", "2");
            let me = self.clone();
            tokio::spawn(async move {
                let ids: Vec<i64> =
                    match me
                        .db()
                        .rows("SELECT tg_id FROM bot_users WHERE blocked=0", [], |r| {
                            r.get(0)
                        }) {
                        Ok(v) => v,
                        Err(e) => {
                            eprintln!("bot: chats for the menu button not read: {}", e);
                            return;
                        }
                    };
                for id in ids {
                    me.set_menu(id).await;
                    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                }
            });
        }
        let me = self.clone();
        tokio::spawn(async move { me.background().await });
        let mut offset = 0i64;
        loop {
            // paused, or the panel is being moved (the messages wait at Telegram for the new panel)
            if self.db().on("bot_paused") || crate::migrate::frozen() {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                continue;
            }
            let res = self.call_res("getUpdates", json!({"offset": offset, "timeout": 30, "allowed_updates": ["message", "callback_query", "pre_checkout_query"]})).await;
            match &res {
                Ok(_) => {
                    self.app
                        .bot_alive
                        .store(now(), std::sync::atomic::Ordering::Relaxed);
                    self.set_poll_error("");
                }
                Err(e) => {
                    self.set_poll_error(e);
                    // a webhook left on this token (it was used by another panel or service) blocks getUpdates
                    if e.contains("webhook is active") {
                        self.best_effort("deleteWebhook", json!({"drop_pending_updates": false}))
                            .await;
                    }
                }
            }
            let up = res.ok();
            let Some(Value::Array(list)) = up else {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                continue;
            };
            // frozen during that long poll: these are left at Telegram (the offset does not move on), the
            // new panel reads them
            if crate::migrate::frozen() {
                continue;
            }
            for u in list {
                offset = u["update_id"].as_i64().unwrap_or(offset) + 1;
                let me = self.clone();
                // too fast: a tap gets a short «slow down», a message is dropped
                if let Some((_, qid)) = self.flood(&u) {
                    if !qid.is_empty() {
                        tokio::spawn(async move {
                            me.answer(&qid, "⏳ چند ثانیه صبر کنید.", false).await
                        });
                    }
                    continue;
                }
                tokio::spawn(async move {
                    if u["callback_query"].is_object() {
                        me.on_callback(&u["callback_query"]).await;
                    } else if u["pre_checkout_query"].is_object() {
                        me.on_pre_checkout(&u["pre_checkout_query"]).await;
                    } else if u["message"]["successful_payment"].is_object() {
                        me.on_stars_paid(&u["message"]).await;
                    } else if u["message"].is_object() {
                        me.on_message(&u["message"]).await;
                    }
                });
            }
        }
    }

    /// The customer's row, written or refreshed; true only for the call that made it (a newcomer, decided by the
    /// insert itself: two messages at once never both count as new)
    fn touch(&self, uid: i64, from: &Value, ref_by: i64) -> bool {
        let name = from["first_name"].as_str().unwrap_or("");
        let lname = from["last_name"].as_str().unwrap_or("");
        let uname = from["username"].as_str().unwrap_or("");
        match self.db().exec("INSERT OR IGNORE INTO bot_users(tg_id,name,joined,ref_by,lname,uname) VALUES(?1,?2,?3,?4,?5,?6)",
            &[&uid, &name, &now(), &ref_by, &lname, &uname]) {
            Ok(1) => true,
            Ok(_) => {
                self.note_write("a customer's row not refreshed", "UPDATE bot_users SET name=?1, lname=?2, uname=?3, blocked=0 WHERE tg_id=?4", &[&name, &lname, &uname, &uid]);
                false
            }
            Err(e) => {
                eprintln!("bot: a customer's row not written: {}", e);
                false
            }
        }
    }

    /// The "type a name for your config" message
    fn name_prompt(&self, why: &str) -> String {
        format!("{}✏️ <b>نام اشتراک</b>\n\n▫️ فقط حروف انگلیسی و عدد\n▫️ از 3 تا 12 حرف، مثل <code>mahtab87</code>\n\n👇 نام را بفرستید:", why)
    }

    /// After the name was asked: go on with the free trial or the plan list.
    async fn after_name(&self, uid: i64, chat: i64, next: &str) {
        match next {
            "trial" => self.trial(uid, chat, 0).await,
            _ => {
                self.pend.lock().unwrap_or_else(|e| e.into_inner()).insert(
                    uid,
                    Pending {
                        kind: "new".into(),
                        ..Default::default()
                    },
                );
                self.plans_menu(chat, 0, "pl").await
            }
        }
    }

    /// Checks a typed config name: Ok(name) or Err(message to send back)
    fn check_name(&self, text: &str, except: i64) -> Result<String, String> {
        let t = text.trim();
        if !valid_cfg_name(t) {
            return Err(self.name_prompt("⚠️ <b>این نام قبول نشد</b>\n\n"));
        }
        if self.db().name_taken(t, except) {
            return Err(format!(
                "⚠️ <b>نام {} قبلاً گرفته شده</b>\n\n▫️ نام دیگری بفرستید، مثل <code>{}7</code>",
                esc(t),
                esc(&t.chars().take(11).collect::<String>())
            ));
        }
        Ok(t.to_string())
    }

    // ============================================================ پیام‌ها
    async fn on_message(&self, m: &Value) {
        let uid = m["from"]["id"].as_i64().unwrap_or(0);
        let chat = m["chat"]["id"].as_i64().unwrap_or(uid);
        // only a person in a private chat with the bot: a group, a channel post or a message without a sender
        // never reaches the shop or the admin tools
        if uid <= 0 || chat != uid || m["chat"]["type"].as_str().is_some_and(|t| t != "private") {
            return;
        }
        let name = m["from"]["first_name"].as_str().unwrap_or("").to_string();
        let text = m["text"].as_str().unwrap_or("").trim().to_string();
        if text.starts_with("/start") {
            let ref_by = text
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.strip_prefix("ref_"))
                .and_then(|s| s.parse::<i64>().ok())
                .filter(|r| *r != uid)
                .unwrap_or(0);
            let known = |id: i64| {
                self.db().with(|c| {
                    c.query_row("SELECT COUNT(*) FROM bot_users WHERE tg_id=?1", [id], |r| {
                        r.get::<_, i64>(0)
                    })
                    .unwrap_or(0)
                }) > 0
            };
            // only someone who really uses the bot can invite; only a newcomer can be invited
            let ref_by = if ref_by > 0 && known(ref_by) {
                ref_by
            } else {
                0
            };
            let fresh = self.touch(uid, &m["from"], ref_by) && ref_by > 0;
            self.waits
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&uid);
            // a new customer from a friend's link: a first-purchase discount for a week, and the friend hears of it
            if fresh {
                self.welcome_friend(uid, ref_by, &name).await;
            }
            if !self.joined(uid).await {
                return self.ask_join(chat).await;
            }
            // a giveaway prize from the channel bot (see `Claim`)
            if let Some(p) = text
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.strip_prefix("c_"))
            {
                return self.claim_prize(uid, chat, p).await;
            }
            // 3.89: t.me/<bot>?start=rn_<token> from the Kanki app: straight to the renewal plans of that account
            if let Some(t) = text
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.strip_prefix("rn_"))
            {
                return self.renew_intent(uid, chat, t).await;
            }
            // 3.89: t.me/<bot>?start=buy (the app's «buy» with no account): the shop at once
            if text.split_whitespace().nth(1) == Some("buy") {
                return self.open_shop(uid, chat, 0).await;
            }
            // t.me/<bot>?start=app (a "download the app" button in the channel): the download menu at once
            if text.split_whitespace().nth(1) == Some("app") {
                let (t, rows) = self.app_menu(true);
                self.send(chat, &t, Some(ik(rows))).await;
                return;
            }
            self.drop_typed(m).await;
            self.edit_ok(chat, 0, &self.tx("welcome"), Some(self.home_kb(uid)))
                .await;
            self.set_menu(uid).await;
            return;
        }
        // the giveaway secret, sent once by an admin (the message is deleted so it doesn't stay in the chat)
        if let Some(k) = text.strip_prefix("/claimkey") {
            if !self.admin(uid) {
                return;
            }
            let k = k.trim();
            self.best_effort(
                "deleteMessage",
                json!({"chat_id": chat, "message_id": m["message_id"]}),
            )
            .await;
            if k.len() < 32 || !k.chars().all(|c| c.is_ascii_alphanumeric()) {
                self.send(
                    chat,
                    "⚠️ کلید دست‌کم 32 حرف است؛ فقط حروف انگلیسی و عدد.",
                    None,
                )
                .await;
                return;
            }
            self.db().set("giveaway_secret", k);
            self.send(chat, "✅ کلید جایزه‌های قرعه‌کشی ذخیره شد.", None)
                .await;
            return;
        }
        self.touch(uid, &m["from"], 0);
        let wait = self
            .waits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&uid);
        let Some(w) = wait else {
            self.edit_ok(chat, 0, &self.tx("txt_menu"), Some(self.home_kb(uid)))
                .await;
            return;
        };
        match w {
            Wait::Receipt(method, q) => self.got_receipt(uid, chat, &name, &method, *q, m).await,
            Wait::TonTx(oid) => {
                self.drop_typed(m).await;
                // the same limit as receipts: after REJECT_LIMIT rejected in 24 hours no transaction is taken
                if !self.admin(uid) && self.rejected_recently(uid) >= REJECT_LIMIT {
                    self.send(chat, "⛔️ <b>ارسال رسید بسته است</b>\n\n▫️ چند رسید شما در 24 ساعت گذشته رد شده است.\n▫️ برای پیگیری به پشتیبانی پیام دهید.", None).await;
                    return;
                }
                let again = |me: &Self| {
                    me.waits
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(uid, Wait::TonTx(oid))
                };
                let kb = Some(ik(vec![
                    vec![b("🔍 بررسی پرداخت", &format!("tchk:{}", oid))],
                    vec![b(&self.bt("home"), "home")],
                ]));
                let Some(h) = crate::pay::hash_in(&text) else {
                    again(self);
                    self.edit_ok(chat, 0, "🔗 <b>لینک تراکنش را بفرستید</b>\n\n▫️ از Tonkeeper، Tonviewer یا Tonscan\n▫️ هش تراکنش هم قبول است", kb).await;
                    return;
                };
                match self.ton_check(oid, Some(&h)).await {
                    Ok(true) => {}
                    Ok(false) => {
                        if self.ton_order(oid).is_some() {
                            again(self);
                            self.edit_ok(chat, 0, "⏳ <b>تراکنش هنوز ثبت نشده است</b>\n\n👇 چند ثانیه بعد «بررسی پرداخت» را بزنید.", kb).await;
                        }
                    }
                    Err(e) => {
                        if self.ton_order(oid).is_some() {
                            again(self);
                        }
                        self.edit_ok(chat, 0, &format!("⚠️ {}", e), kb).await;
                    }
                }
            }
            Wait::CfgName(next) => {
                self.drop_typed(m).await;
                match self.check_name(&text, 0) {
                    Ok(n) => {
                        if !self.note_write(
                            "a config name not saved",
                            "UPDATE bot_users SET cfg_name=?1 WHERE tg_id=?2",
                            &[&n, &uid],
                        ) {
                            self.send(
                                chat,
                                "⚠️ <b>نام ذخیره نشد</b>\n\n▫️ چند لحظه بعد دوباره بفرستید.",
                                None,
                            )
                            .await;
                            return;
                        }
                        self.after_name(uid, chat, &next).await;
                    }
                    Err(e) => {
                        self.waits
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(uid, Wait::CfgName(next));
                        self.edit_ok(
                            chat,
                            0,
                            &e,
                            Some(ik(vec![vec![b(&self.bt("back"), "home")]])),
                        )
                        .await;
                    }
                }
            }
            Wait::Rename(id) => {
                let Some(u) = self.db().user(id).filter(|_| self.admin(uid)) else {
                    return;
                };
                match self.check_name(&text, id) {
                    Ok(n) => {
                        let renamed = self
                            .db()
                            .exec("UPDATE users SET username=?1 WHERE id=?2", &[&n, &id]);
                        if let Err(e) = renamed {
                            self.send(
                                chat,
                                &format!("⚠️ نام عوض نشد: <code>{}</code>", esc(&e)),
                                None,
                            )
                            .await;
                            return;
                        }
                        if u.tg_id == uid {
                            self.note_write(
                                "the admin's config name not saved",
                                "UPDATE bot_users SET cfg_name=?1 WHERE tg_id=?2",
                                &[&n, &uid],
                            );
                        }
                        let a = self.app.clone();
                        tokio::spawn(async move { sync::sync_all(&a).await });
                        let u2 = self.db().user(id).unwrap_or(u);
                        self.send(chat, &format!("✅ <b>نام تغییر کرد</b>\n\n▫️ نام تازه: <b>{}</b>\n▫️ کد و لینک همان است\n\n{}", esc(&n), self.account_msg(&u2)),
                            Some(self.acct_kb(&u2, vec![vec![b(&self.bt("home"), "home")]]))).await;
                    }
                    Err(e) => {
                        self.waits
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(uid, Wait::Rename(id));
                        self.send(
                            chat,
                            &e,
                            Some(ik(vec![vec![b(&self.bt("back"), &format!("acc:{}", id))]])),
                        )
                        .await;
                    }
                }
            }
            Wait::DiscountUse => {
                self.drop_typed(m).await;
                let code = text.to_uppercase();
                // 5 tries an hour: a code cannot be found by guessing
                if !self.admin(uid) && !crate::limit::hit("disc", &uid.to_string(), 5, 3600) {
                    self.edit_ok(
                        chat,
                        0,
                        "⏳ <b>چند بار کد اشتباه زده شد</b>\n\n▫️ یک ساعت بعد دوباره امتحان کنید.",
                        Some(self.home_kb(uid)),
                    )
                    .await;
                    return;
                }
                let started = self
                    .pend
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&uid)
                    .cloned()
                    .unwrap_or_default();
                let found = self.code_percent(uid, &code);
                // a real code that does not take this purchase says why
                let why = found
                    .and_then(|_| self.code_rule(uid, &code, &started))
                    .unwrap_or_else(|| "این کد تخفیف معتبر نیست یا به پایان رسیده است.".into());
                match found.filter(|_| self.code_rule(uid, &code, &started).is_none()) {
                    Some(p) => {
                        let plan_id = {
                            let mut g = self.pend.lock().unwrap_or_else(|e| e.into_inner());
                            let pe = g.entry(uid).or_default();
                            pe.discount = code.clone();
                            pe.percent = p;
                            pe.at = now();
                            pe.plan
                        };
                        self.show_plan(chat, None, uid, plan_id).await;
                    }
                    None => {
                        // the plan again, with the code button: the customer can try once more or pay without it
                        self.waits
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(uid, Wait::DiscountUse);
                        let pe = self
                            .pend
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get(&uid)
                            .cloned()
                            .unwrap_or_default();
                        // back to the same plan page, keeping a renewal a renewal
                        let back = match (pe.plan, pe.kind.as_str()) {
                            (0, _) => "home".to_string(),
                            (pid, "renew") if pe.target > 0 => format!("rpl:{}:{}", pid, pe.target),
                            (pid, _) => format!("pl:{}", pid),
                        };
                        self.edit_ok(
                            chat,
                            0,
                            &page(
                                "❌ کد تخفیف قبول نشد",
                                &[&format!("▫️ {}", why), "👇 کد دیگری بفرستید:"],
                            ),
                            Some(ik(vec![vec![b(&self.bt("back"), &back)]])),
                        )
                        .await;
                    }
                }
            }
            other if self.admin(uid) => self.admin_input(uid, chat, other, &text, m).await,
            _ => {}
        }
    }

    /// A setting as a whole number in [lo, hi] (0 when unset or not a number)
    fn num_set(&self, k: &str, lo: i64, hi: i64) -> i64 {
        self.db()
            .get(k)
            .trim()
            .parse::<f64>()
            .map(|x| x as i64)
            .unwrap_or(0)
            .clamp(lo, hi)
    }

    /// The finished trial's code («TEST15») and the win-back code («BACK20»), named after their percent
    fn test_code(&self) -> String {
        format!("TEST{}", self.num_set("trial_offer_pct", 0, 90))
    }

    fn back_code(&self) -> String {
        format!("BACK{}", self.num_set("back_pct", 0, 90))
    }

    fn is_personal(&self, code: &str) -> bool {
        code == self.test_code() || code == self.back_code()
    }

    /// The percent of a personal code typed by the customer it was given to, while it is good: the trial's code is
    /// their first-purchase offer (until it ends or they buy), the win-back code is theirs for `back_hours`
    fn personal_code(&self, uid: i64, code: &str) -> Option<i64> {
        if code == self.test_code() {
            let p = self.offer(uid).0;
            return (p > 0).then_some(p);
        }
        if code == self.back_code() {
            let until: i64 = self
                .db()
                .get(&format!("pc_back:{}", uid))
                .parse()
                .unwrap_or(0);
            let p = self.num_set("back_pct", 0, 90);
            return (until > now() && p > 0).then_some(p);
        }
        None
    }

    /// A code's percent for this customer: their personal code first, then the shop's discount codes
    fn code_percent(&self, uid: i64, code: &str) -> Option<i64> {
        self.personal_code(uid, code)
            .or_else(|| self.discount_percent(code))
    }

    /// The percent of a discount code that can be used now (it exists, has uses left and is not expired)
    fn discount_percent(&self, code: &str) -> Option<i64> {
        self.db().with(|c| c.query_row(
            // the uses still free: an order that is open (paid or not yet) already holds one, so a last use cannot
            // be put on several orders at once and delivered to all of them
            "SELECT percent FROM discounts WHERE code=?1 AND (COALESCE(expires,0)=0 OR expires>?2) AND uses_left > \
             (SELECT COUNT(*) FROM orders WHERE discount=?1 AND status IN ('waiting','pending','paid','approved') AND created>?3)",
            rusqlite::params![code, now(), now() - 86400], |r| r.get(0)).ok())
    }

    /// Why a shop code does not take this purchase (its own rules: new or renewal, tier, smallest price, uses of one
    /// person), for the customer; None = it does. A code that cannot be checked is not taken.
    fn code_rule(&self, uid: i64, code: &str, pe: &Pending) -> Option<String> {
        if self.is_personal(code) {
            return None;
        }
        let p = self.plan(pe.plan)?;
        let b = self.buy_of(uid, &p, pe);
        self.db()
            .with(|c| crate::campaign::code_rule(c, code, &b, now()))
            .unwrap_or_else(|e| {
                eprintln!("bot: the rules of a code were not read: {}", e);
                Some("این کد الان بررسی نشد؛ چند لحظه بعد دوباره امتحان کنید.".into())
            })
    }

    /// Is the discount of this purchase still good (the same code with the same percent)? When it is not, it is
    /// taken off the purchase, so the price is shown again without it.
    fn discount_still_ok(&self, uid: i64, pe: &Pending) -> bool {
        if pe.discount.is_empty()
            || (self.code_percent(uid, &pe.discount) == Some(pe.percent)
                && self.code_rule(uid, &pe.discount, pe).is_none())
        {
            return true;
        }
        if let Some(x) = self
            .pend
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&uid)
        {
            x.discount.clear();
            x.percent = 0;
        }
        false
    }

    /// The discount was used up, deleted or expired since it was typed: the plan again, at its price now
    async fn discount_gone(&self, uid: i64, chat: i64, pe: &Pending) {
        self.send(
            chat,
            &format!(
                "⚠️ <b>کد {} دیگر معتبر نیست</b>\n\n▫️ قیمت بدون آن حساب شد.",
                esc(&pe.discount)
            ),
            None,
        )
        .await;
        self.show_plan(chat, None, uid, pe.plan).await;
    }

    async fn ask_join(&self, chat: i64) {
        let ch = self.db().get("channel");
        let link = format!("url:https://t.me/{}", ch.trim_start_matches('@'));
        self.send(
            chat,
            &page(
                "📢 عضویت در کانال",
                &[
                    &fact("کانال", &ltr(&esc(&ch))),
                    "👇 عضو شوید و «عضو شدم» را بزنید.",
                ],
            ),
            Some(ik(vec![
                vec![b("📢 عضویت در کانال", &link)],
                vec![b("✅ عضو شدم", "home")],
            ])),
        )
        .await;
    }

    /// The receipt of a payment the customer was told to make (`q`): an order that waits for the admin. The money is on
    /// its way by now, so nothing that changed since refuses it: the admin sees it with the receipt and decides. Only a
    /// receipt that already stands for another order is refused at once.
    async fn got_receipt(
        &self,
        uid: i64,
        chat: i64,
        name: &str,
        method: &str,
        q: Quoted,
        m: &Value,
    ) {
        // the next message is the receipt again (this one was not taken)
        let again = |q: Quoted| {
            self.waits
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(uid, Wait::Receipt(method.to_string(), Box::new(q)));
        };
        // at most 3 receipts an hour from one customer (the admins are not flooded with made-up ones)
        if !self.admin(uid) && !crate::limit::hit("receipt", &uid.to_string(), 3, 3600) {
            again(q);
            self.send(
                chat,
                "⏳ <b>رسیدهای شما در حال بررسی است</b>\n\n▫️ رسید بعدی را یک ساعت دیگر بفرستید.",
                None,
            )
            .await;
            return;
        }
        // receipts an admin rejected: after REJECT_LIMIT in 24 hours no new one is taken (fake receipts)
        if !self.admin(uid) && self.rejected_recently(uid) >= REJECT_LIMIT {
            self.send(chat, "⛔️ <b>ارسال رسید بسته است</b>\n\n▫️ چند رسید شما در 24 ساعت گذشته رد شده است.\n▫️ برای پیگیری به پشتیبانی پیام دهید.", None).await;
            return;
        }
        let pe = &q.pe;
        let Some(p) = self.plan(pe.plan).filter(|p| self.plan_fits(p, pe)) else {
            self.send(chat, "⚠️ <b>این پلن دیگر موجود نیست</b>\n\n▫️ اگر واریز کرده‌اید، رسید را برای پشتیبانی بفرستید.", None).await;
            return;
        };
        let photo = m["photo"]
            .as_array()
            .and_then(|a| a.last())
            .and_then(|x| x["file_id"].as_str())
            .map(|s| s.to_string());
        // a card payment is shown by the photo of its receipt; a crypto one by that or its transaction id (one word)
        let txid = m["text"].as_str().map(|s| s.trim()).filter(|s| {
            method != "card" && (8..=200).contains(&s.len()) && !s.contains(char::is_whitespace)
        });
        let (reference, proof) = match (&photo, txid) {
            (Some(f), _) => (f.clone(), Proof::photo(m)),
            (None, Some(t)) => (t.to_string(), Proof::tx(t)),
            (None, None) => {
                again(q);
                let ask = if method == "card" {
                    "📸 <b>عکس رسید</b> را بفرستید."
                } else {
                    "📸 <b>عکس رسید</b> یا <b>TXID</b> تراکنش را بفرستید."
                };
                self.send(chat, ask, None).await;
                return;
            }
        };
        // what the admin should know besides the receipt itself
        let mut warn = vec![];
        let what = self.buy_of(uid, &p, pe);
        let open = self
            .db()
            .with(|c| crate::campaign::still_open(c, &q.deal, &what, now()))
            .unwrap_or_else(|e| {
                eprintln!("bot: the deal of a receipt was not checked: {}", e);
                false
            });
        let code_ok = !q.deal.key.starts_with("code:")
            || self.code_percent(uid, &pe.discount) == Some(pe.percent);
        if !(open && code_ok) {
            warn.push(
                "⚠️ تخفیف این سفارش دیگر معتبر نیست (تمام، حذف یا منقضی شده، یا سهم این مشتری پر شده)"
                    .to_string(),
            );
        }
        if now() - q.at > QUOTE_OLD {
            warn.push(format!(
                "⏱ مشتری این مبلغ را {} ساعت پیش دیده است",
                (now() - q.at) / 3600
            ));
        }
        if !m["forward_origin"].is_null() || !m["forward_date"].is_null() {
            warn.push("↪️ این رسید فوروارد شده است".to_string());
        }
        let alike = self.alike(&proof);
        if !alike.is_empty() {
            warn.push(format!(
                "⚠️ این عکس عین رسید سفارش {} است؛ دقیق بررسی کنید",
                ltr(&alike)
            ));
        }
        let deal = &q.deal;
        let amount = if method == "card" {
            q.toman.to_string()
        } else {
            q.usd.to_string()
        };
        let oid = match self.new_order(
            uid, &p, pe, deal, method, &amount, "pending", &reference, &proof,
        ) {
            Ok(oid) => oid,
            Err(why) => {
                again(q);
                self.send(
                    chat,
                    &format!("{}\n\n▫️ رسید همین پرداخت را دوباره بفرستید.", why),
                    None,
                )
                .await;
                return;
            }
        };
        // the purchase is an order now: another receipt starts from the plan again (never a second order of it)
        {
            let mut g = self.pend.lock().unwrap_or_else(|e| e.into_inner());
            if g.get(&uid).is_some_and(|x| x.plan == pe.plan) {
                g.remove(&uid);
            }
        }
        self.edit_ok(
            chat,
            0,
            &page(
                "✅ رسید شما ثبت شد",
                &[
                    &[
                        fact("سفارش", &ltr(&format!("#{}", oid))),
                        fact("وضعیت", "در حال بررسی"),
                    ]
                    .join("\n"),
                    "⏳ بعد از تأیید، اشتراک همین‌جا فرستاده می‌شود.",
                ],
            ),
            Some(self.home_kb(uid)),
        )
        .await;
        // what the price was lowered by, and what the delivery adds
        let mut got = match deal.key.as_str() {
            "offer" => format!("\n🎁 تخفیف خرید اول {}%", deal.pct),
            "app" => format!("\n📱 تخفیف تست اپ {}%", deal.pct),
            k if k.starts_with("camp:") => {
                format!("\n🎉 {} · تخفیف {}%", esc(&deal.title), deal.pct)
            }
            k if k.starts_with("code:") => {
                format!("\n🎟 {} ({}%)", esc(&pe.discount), deal.pct)
            }
            _ => String::new(),
        };
        if deal.bonus > 0 {
            got.push_str(&format!("\n🎉 {}", esc(&deal.bonus_text)));
        }
        for w in &warn {
            got.push_str(&format!("\n{}", w));
        }
        let cap = format!(
            "🧾 <b>سفارش جدید #{}</b>\n👤 {} · <code>{}</code>\n🗂 {}\n📦 {} ({})\n💳 {} · {}{}",
            oid,
            esc(name),
            uid,
            self.history(uid, oid),
            esc(&p.name),
            match pe.kind.as_str() {
                "renew" => "تمدید",
                "upgrade" => "ارتقای سطح",
                _ => "جدید",
            },
            method,
            if method == "card" {
                toman(q.toman)
            } else {
                format!("{}$", amount)
            },
            got
        );
        let kb = ik(vec![vec![
            b("✅ تأیید", &format!("ap:{}", oid)),
            b("❌ رد", &format!("rj:{}", oid)),
        ]]);
        if photo.is_some() {
            self.notify_order(oid, &cap, kb, photo).await;
        } else {
            self.notify_order(
                oid,
                &format!("{}\n\nTXID: <code>{}</code>", cap, esc(&reference)),
                kb,
                None,
            )
            .await;
        }
    }

    /// The orders whose receipt was a picture of the very same size: «#12، #15» ("" = none)
    fn alike(&self, p: &Proof) -> String {
        if p.look.is_empty() {
            return String::new();
        }
        self.db()
            .rows(
                "SELECT id FROM orders WHERE proof_look=?1 ORDER BY id DESC LIMIT 3",
                [&p.look],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or_else(|e| {
                eprintln!("bot: earlier receipts not read: {}", e);
                vec![]
            })
            .iter()
            .map(|x| format!("#{}", x))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The customer in one line for the admin who judges a receipt: purchases, rejected receipts, others that wait
    fn history(&self, uid: i64, but: i64) -> String {
        let n = |st: &str| {
            self.db().with(|c| {
                c.query_row(
                    "SELECT COUNT(*) FROM orders WHERE tg_id=?1 AND status=?2 AND id<>?3",
                    rusqlite::params![uid, st, but],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap_or_else(|e| {
                    eprintln!("bot: a customer's orders not read: {}", e);
                    0
                })
            })
        };
        let (done, bad, open) = (n("done"), n("rejected"), n("pending"));
        let mut v = vec![if done > 0 {
            format!("{} خرید", done)
        } else {
            "اولین خرید".to_string()
        }];
        if bad > 0 {
            v.push(format!("⚠️ {} رسید ردشده", bad));
        }
        if open > 0 {
            v.push(format!("{} رسید دیگر در صف", open));
        }
        v.join(" · ")
    }

    #[allow(clippy::too_many_arguments)]
    /// The order of a purchase, written before any payment starts, with the deal it was priced with. Err (for the
    /// customer) when it cannot be written, its upgrade quote is no longer good (`upgrade::still_good`), or its deal was
    /// taken meanwhile (the last use, another order of the same person): nothing is charged then.
    fn new_order(
        &self,
        uid: i64,
        p: &Plan,
        pe: &Pending,
        deal: &crate::campaign::Deal,
        method: &str,
        amount: &str,
        status: &str,
        reference: &str,
        proof: &Proof,
    ) -> Result<i64, String> {
        let kind = if pe.kind.is_empty() {
            "new".to_string()
        } else {
            pe.kind.clone()
        };
        let at = now();
        // a receipt is for money already sent: it is always kept, the admin decides; a gateway payment starts only
        // on a quote that is still good
        if status == "waiting" {
            if let Some(why) = self.quote_problem(p.id) {
                return Err(why);
            }
        }
        let b = self.buy_of(uid, p, pe);
        // a code that a better campaign replaced is not spent
        let code = if deal.key.starts_with("code:") {
            pe.discount.as_str()
        } else {
            ""
        };
        let oid = self
            .db()
            .immediate(|c| {
                let e = |e: rusqlite::Error| e.to_string();
                if status == "waiting" && !crate::campaign::still_open(c, deal, &b, at).map_err(e)? {
                    return Ok(Err(DEAL_GONE));
                }
                // one receipt, one order: whoever sends it again (a rejected one may be sent once more)
                let used: bool = !proof.id.is_empty()
                    && c.query_row(
                        "SELECT EXISTS(SELECT 1 FROM orders WHERE proof=?1 AND status NOT IN ('rejected','failed'))",
                        [&proof.id],
                        |r| r.get(0),
                    )
                    .map_err(e)?;
                if used {
                    return Ok(Err(RECEIPT_USED));
                }
                c.execute(
                    "INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created,src,deal,bonus,pct,proof,proof_look) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
                    rusqlite::params![uid, p.id, kind, pe.target, method, amount, status, reference, code, at, if pe.app { "app" } else { "" }, deal.key, deal.bonus, deal.pct, proof.id, proof.look],
                )
                .map_err(e)?;
                Ok(Ok(c.last_insert_rowid()))
            })
            .map_err(|e| {
                eprintln!("bot: order of {} not written: {}", uid, e);
                "⚠️ <b>سفارش ثبت نشد</b>\n\n▫️ چند لحظه بعد دوباره امتحان کنید.".to_string()
            })?
            .map_err(|why: &str| why.to_string())?;
        // the code belongs to this order now: an old button of the same purchase cannot use it again
        if !pe.discount.is_empty() {
            if let Some(x) = self
                .pend
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_mut(&uid)
            {
                x.discount.clear();
                x.percent = 0;
            }
        }
        if pe.app && !pe.intent.is_empty() {
            crate::appapi::intent_order(&self.app, &pe.intent, oid);
        }
        Ok(oid)
    }

    /// Why an upgrade invoice can no longer be paid (its quote ran out or the account changed since), for the customer;
    /// None for every other plan
    fn quote_problem(&self, pid: i64) -> Option<String> {
        match crate::upgrade::still_good(self.db(), pid, now()) {
            Ok(()) => None,
            Err(why) if why == "expired" || why == "changed" => Some(
                "⏱ <b>قیمت این ارتقا دیگر معتبر نیست</b>\n\n▫️ دوباره «ارتقا» را بزنید."
                    .to_string(),
            ),
            Err(why) => {
                eprintln!("bot: upgrade quote {} not checked: {}", pid, why);
                Some("⚠️ <b>سفارش ثبت نشد</b>\n\n▫️ چند لحظه بعد دوباره امتحان کنید.".to_string())
            }
        }
    }

    /// The gateway reference of a waiting order (an authority, a payment id, a memo); Err when it is not stored (the
    /// payment could never be matched, so it must not start)
    fn order_ref(&self, oid: i64, reference: &str) -> Result<(), String> {
        match self
            .db()
            .exec("UPDATE orders SET ref=?1 WHERE id=?2", &[&reference, &oid])
        {
            Ok(1) => Ok(()),
            Ok(_) => Err(format!("order {} is gone", oid)),
            Err(e) => Err(e),
        }
    }

    /// A waiting order whose payment never started (the gateway refused, the invoice was not made): `failed`, so it
    /// never counts as open and the sweep removes it
    fn order_failed(&self, oid: i64, why: &str) {
        eprintln!("bot: order {} failed to start: {}", oid, why);
        if let Err(e) = self.db().exec(
            "UPDATE orders SET status='failed' WHERE id=?1 AND status='waiting'",
            &[&oid],
        ) {
            eprintln!("bot: order {} not marked failed: {}", oid, e);
        }
    }

    /// A database write whose failure changes nothing for the customer (a name, a flag): logged under `what`
    fn note_write(&self, what: &str, sql: &str, p: &[&dyn rusqlite::ToSql]) -> bool {
        match self.db().exec(sql, p) {
            Ok(_) => true,
            Err(e) => {
                eprintln!("bot: {}: {}", what, e);
                false
            }
        }
    }

    /// A Bot API call nothing waits on (a chat action, removing an old message): its failure is logged
    async fn best_effort(&self, m: &str, body: Value) {
        if let Err(e) = self.call_res(m, body).await {
            eprintln!(
                "bot: {} failed: {}",
                m,
                e.chars().take(200).collect::<String>()
            );
        }
    }

    // ============================================================ دکمه‌ها
    async fn on_callback(&self, q: &Value) {
        let qid = q["id"].as_str().unwrap_or("").to_string();
        let head = q["data"]
            .as_str()
            .unwrap_or("")
            .split(':')
            .next()
            .unwrap_or("")
            .to_string();
        if ALERT_HEADS.contains(&head.as_str()) {
            self.on_callback_inner(q).await;
        } else {
            // 3.74: the tap is answered at once (the button stops loading), side by side with the work it starts
            tokio::join!(self.answer(&qid, "", false), self.on_callback_inner(q));
        }
        // every tap gets exactly one answer (so the button stops loading): the handler's alert, or an empty one
        let done = self
            .answered
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&qid)
            .is_some();
        if !done {
            self.call(
                "answerCallbackQuery",
                json!({"callback_query_id": qid, "text": "", "show_alert": false}),
            )
            .await;
        }
    }

    /// Sales are closed (the "sales" switch is off) for this customer; admins can still buy
    fn sales_closed(&self, uid: i64) -> bool {
        !self.db().on("sales_on") && !self.admin(uid)
    }

    async fn on_callback_inner(&self, q: &Value) {
        let uid = q["from"]["id"].as_i64().unwrap_or(0);
        let chat = q["message"]["chat"]["id"].as_i64().unwrap_or(uid);
        // a tap under a message in a group or a channel (or without a sender) is not a customer's: nothing runs
        if uid <= 0
            || chat != uid
            || q["message"]["chat"]["type"]
                .as_str()
                .is_some_and(|t| t != "private")
        {
            return;
        }
        let qid = q["id"].as_str().unwrap_or("").to_string();
        let d = q["data"].as_str().unwrap_or("").to_string();
        // a menu button under a message that delivered something (a config, a file, a subscription link) opens the
        // menu as a new message: editing would wipe what the customer got. Other menus are edited in place.
        let nav = d == "home" || MAIN_BTNS.contains(&d.as_str()) || d.starts_with("acc:");
        let mid = if nav && keeps(&q["message"]) {
            0
        } else {
            q["message"]["message_id"].as_i64().unwrap_or(0)
        };
        self.touch(uid, &q["from"], 0);
        let back_lbl = self.bt("back");
        let back = |to: &str| vec![b(&back_lbl, to)];

        if !self.joined(uid).await {
            return self.ask_join(chat).await;
        }

        match d.as_str() {
            "home" => {
                self.waits
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&uid);
                return self
                    .edit(chat, mid, &self.tx("welcome"), Some(self.home_kb(uid)))
                    .await;
            }
            "buy" => return self.open_shop(uid, chat, mid).await,
            // «use my Telegram name»: the name made from it, then on with the purchase or the trial
            "cfgsk:buy" | "cfgsk:trial" => {
                let Some(h) = self.name_hint(uid) else { return };
                if !self.note_write(
                    "a config name not saved",
                    "UPDATE bot_users SET cfg_name=?1 WHERE tg_id=?2",
                    &[&h, &uid],
                ) {
                    self.send(
                        chat,
                        "⚠️ <b>نام ذخیره نشد</b>\n\n▫️ چند لحظه بعد دوباره بفرستید.",
                        None,
                    )
                    .await;
                    return;
                }
                self.waits
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&uid);
                return self
                    .after_name(
                        uid,
                        chat,
                        if d.ends_with("trial") { "trial" } else { "buy" },
                    )
                    .await;
            }
            // 3.82: one free trial in the bot, the V2Ray one (the Kanki app has its own VIP trial inside the app);
            // `trial:v` / `trial:k` of an older message open the same
            "trial" | "trial:v" | "trial:k" => {
                if self.db().on("trial_on") && !self.trial_taken(uid) && self.needs_name(uid) {
                    let (t, kb) = self.name_ask(uid, "trial");
                    return self.edit(chat, mid, &t, Some(kb)).await;
                }
                return self.trial(uid, chat, mid).await;
            }
            "my" | "renew" => {
                let accs = self.db().users_of_tg(uid);
                if accs.is_empty() {
                    return self
                        .edit(
                            chat,
                            mid,
                            "📦 <b>سرویس‌های من</b>\n\n▫️ هنوز سرویسی ندارید.",
                            Some(ik(vec![vec![b(&self.bt("buy"), "buy")], back("home")])),
                        )
                        .await;
                }
                let pre = if d == "my" { "acc" } else { "rnw" };
                // two a row: the state and the name of each account
                // «🟢 sara · 👑»: the state, the name and the category's icon
                let mut rows: Kb = grid(
                    accs.iter()
                        .map(|u| {
                            b(
                                &format!(
                                    "{} {} · {}",
                                    if u.active() { "🟢" } else { "🔴" },
                                    u.username,
                                    tier_icon(u.tier())
                                ),
                                &format!("{}:{}", pre, u.id),
                            )
                        })
                        .collect(),
                    2,
                );
                rows.push(back("home"));
                return self
                    .edit(
                        chat,
                        mid,
                        if d == "my" {
                            "📦 <b>سرویس‌های من</b>\n\n👇 سرویس خود را انتخاب کنید:"
                        } else {
                            "🔄 <b>تمدید اشتراک</b>\n\n👇 سرویس خود را انتخاب کنید:"
                        },
                        Some(ik(rows)),
                    )
                    .await;
            }
            "ref" => {
                let (t, kb) = self.ref_page(uid).await;
                return self.edit(chat, mid, &t, Some(kb)).await;
            }
            "app" => {
                let (text, rows) = self.app_menu(true);
                return self.edit(chat, mid, &text, Some(ik(rows))).await;
            }
            "app2" => {
                let (text, rows) = self.app_menu(false);
                self.send(chat, &text, Some(ik(rows))).await;
                return;
            }
            "guide" => {
                let g = self.guides();
                if g.len() == 1 {
                    return self.send_guide(chat, &g[0]).await;
                }
                if g.is_empty() {
                    // no video yet: the written guide of the newest account (device, then app)
                    let accs = self.db().users_of_tg(uid);
                    let Some(u) = accs.iter().find(|u| u.active()).or(accs.first()) else {
                        return self
                            .edit(
                                chat,
                                mid,
                                "📖 <b>راهنمای اتصال</b>\n\n▫️ اول یک اشتراک یا تست رایگان بگیرید.",
                                Some(ik(vec![
                                    vec![b(&self.bt("buy"), "buy"), b(&self.bt("trial"), "trial")],
                                    back("home"),
                                ])),
                            )
                            .await;
                    };
                    return self
                        .edit(
                            chat,
                            mid,
                            &page(
                                "📖 راهنمای اتصال",
                                &[
                                    &fact("اشتراک", &esc(&u.username)),
                                    "👇 دستگاه خود را انتخاب کنید:",
                                ],
                            ),
                            Some(ik(vec![self.how_devices_kb(u.id), back("home")])),
                        )
                        .await;
                }
                let mut rows: Kb = g
                    .iter()
                    .map(|x| {
                        vec![b(
                            &format!("🎬 {}", x["title"].as_str().unwrap_or("")),
                            &format!("gd:{}", x["id"].as_i64().unwrap_or(0)),
                        )]
                    })
                    .collect();
                rows.push(back("home"));
                return self
                    .edit(chat, mid, &self.tx("txt_guides"), Some(ik(rows)))
                    .await;
            }
            "guide1" => {
                if let Some(g) = self.guides().first() {
                    self.send_guide(chat, g).await;
                }
                return;
            }
            "support" => {
                let sup = self.db().get("support").trim().to_string();
                // @id or a t.me link: a button that opens the chat; the @id isolated (never «kanki_support@»)
                let mut rows: Kb = vec![];
                if let Some(l) = self.support_link() {
                    rows.push(vec![b("💬 پیام به پشتیبانی", &format!("url:{}", l))]);
                }
                rows.push(back("home"));
                return self
                    .edit(
                        chat,
                        mid,
                        &page(
                            "💬 پشتیبانی",
                            &[
                                &fact(
                                    "آیدی",
                                    &if sup.is_empty() {
                                        "—".to_string()
                                    } else {
                                        ltr(&esc(&sup))
                                    },
                                ),
                                "👇 نام اشتراک و مشکل خود را بنویسید.",
                            ],
                        ),
                        Some(ik(rows)),
                    )
                    .await;
            }
            "disc" => {
                self.waits
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(uid, Wait::DiscountUse);
                return self
                    .edit(
                        chat,
                        mid,
                        "🎟 <b>کد تخفیف</b>\n\n👇 کد خود را بفرستید:",
                        Some(ik(vec![back("home")])),
                    )
                    .await;
            }
            _ => {}
        }

        let (head, rest) = d.split_once(':').unwrap_or((d.as_str(), ""));
        // a button of an older message (a plan, a renewal, a payment method) must not sell while sales are closed
        if matches!(
            head,
            "pcat" | "psv" | "pl" | "rpl" | "pay" | "npc" | "rnw" | "rbk"
        ) && self.sales_closed(uid)
        {
            return self
                .edit(chat, mid, SALES_CLOSED, Some(ik(vec![back("home")])))
                .await;
        }
        match head {
            "apk" => return self.send_apk(chat, rest).await,
            // the connection guide: hw:<account> (devices), hw:<account>:<device> (apps), hw:<account>:<device>:<app>
            "hw" => {
                let mut parts = rest.split(':');
                let id: i64 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
                let Some(u) = self
                    .app
                    .db
                    .user(id)
                    .filter(|u| u.tg_id == uid || self.admin(uid))
                else {
                    return;
                };
                let os = parts.next().filter(|o| ["a", "i", "w"].contains(o));
                match (os, parts.next()) {
                    (None, _) => {
                        self.send(
                            chat,
                            "📲 <b>دستگاه خود را انتخاب کنید</b>",
                            Some(ik(vec![self.how_devices_kb(u.id)])),
                        )
                        .await;
                    }
                    (Some(os), None) => {
                        let (t, rows) = self.how_device(&u, os);
                        self.send(chat, &t, Some(ik(rows))).await;
                    }
                    (Some(os), Some(app)) => self.how_app(chat, &qid, &u, os, app).await,
                }
                return;
            }
            "gd" => {
                if let Some(g) = self.guide(rest.parse().unwrap_or(0)) {
                    self.send_guide(chat, &g).await;
                }
                return;
            }
            "cfg" => {
                let mut parts = rest.split(':');
                let id: i64 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
                let code = parts.next().unwrap_or("");
                if let Some(u) = self
                    .app
                    .db
                    .user(id)
                    .filter(|u| u.tg_id == uid || self.admin(uid))
                {
                    self.send_configs(chat, &qid, &u, code).await;
                }
                return;
            }
            // the AmneziaVPN backup: first the platform, then the file
            "amz" | "amp" => {
                let mut parts = rest.split(':');
                let id: i64 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
                let Some(u) = self
                    .app
                    .db
                    .user(id)
                    .filter(|u| u.tg_id == uid || self.admin(uid))
                else {
                    return;
                };
                if head == "amz" {
                    let row = crate::amnezia::PLATFORMS
                        .iter()
                        .map(|p| b(p.2, &format!("amp:{}:{}", u.id, p.0)))
                        .collect();
                    self.send(chat, "📦 <b>بکاپ AmneziaVPN</b>\n\n▫️ همه‌ی سرورها در یک فایل\n\n👇 دستگاه خود را انتخاب کنید:", Some(ik(vec![row]))).await;
                } else {
                    self.send_amnezia(chat, &qid, &u, parts.next().unwrap_or(""))
                        .await;
                }
                return;
            }
            "pcat" | "psv" => {
                // pcat:<mode>:<category>[:<service>], psv:<mode>[:<service>] (no service = the service menu)
                let mut parts = rest.split(':');
                let mode = parts.next().filter(|m| !m.is_empty()).unwrap_or("b");
                let sel = if head == "pcat" {
                    parts.next().unwrap_or("m")
                } else {
                    "m"
                };
                let svc = service_of_code(parts.next().unwrap_or(""));
                let pattern = if mode == "b" {
                    "pl".to_string()
                } else {
                    format!("rpl:{{}}:{}", mode.get(1..).unwrap_or("0"))
                };
                return self.plans_menu_sel(chat, mid, &pattern, sel, svc).await;
            }
            "pl" | "rpl" => {
                let mut parts = rest.split(':');
                let pid: i64 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
                {
                    let mut g = self.pend.lock().unwrap_or_else(|e| e.into_inner());
                    let pe = g.entry(uid).or_default();
                    pe.plan = pid;
                    pe.at = now();
                    if head == "rpl" {
                        let target: i64 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
                        // 3.89: a renewal the app handed over (`renew_intent`) is for the account its token named
                        let handed =
                            pe.app && pe.kind == "renew" && target > 0 && pe.target == target;
                        // the account in the button must be the buyer's own (or the buyer is an admin)
                        let mine = handed
                            || self
                                .app
                                .db
                                .user(target)
                                .map(|u| u.tg_id == uid || self.admin(uid))
                                .unwrap_or(false);
                        let target = if mine { target } else { 0 };
                        // the win-back code (or the app trial's offer) of this same renewal stays; anything else from
                        // before is dropped
                        let same = pe.kind == "renew" && pe.target == target && target > 0;
                        let (discount, percent, app, intent) = if same {
                            (pe.discount.clone(), pe.percent, pe.app, pe.intent.clone())
                        } else {
                            (String::new(), 0, false, String::new())
                        };
                        *pe = Pending {
                            plan: pid,
                            at: now(),
                            kind: "renew".into(),
                            target,
                            discount,
                            percent,
                            app,
                            intent,
                        };
                    } else {
                        // a plan from the shop is a new purchase: a renewal or an upgrade left from before is not
                        // carried into it
                        *pe = Pending {
                            plan: pid,
                            at: now(),
                            kind: "new".into(),
                            ..Default::default()
                        };
                    }
                }
                let pe = self
                    .pend
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&uid)
                    .cloned()
                    .unwrap_or_default();
                let fits = self
                    .plan_on_sale(pid)
                    .is_some_and(|p| self.plan_fits(&p, &pe));
                if head == "rpl" && !fits {
                    return self.edit(chat, mid, "⚠️ <b>این پلن برای تمدید نیست</b>\n\n▫️ برای سطح بالاتر، «ارتقا» را بزنید.",
                        Some(ik(vec![vec![b(&self.bt("back"), "home")]]))).await;
                }
                self.show_plan(chat, Some(mid), uid, pid).await;
                return;
            }
            "pay" => return self.pay(uid, chat, mid, rest).await,
            "npc" => return self.np_start(uid, chat, mid, rest).await,
            "tchk" => {
                let oid: i64 = rest.parse().unwrap_or(0);
                let Some(o) = self.order(oid) else { return };
                if o.1 != uid {
                    return;
                }
                if o.6 == "done" || o.6 == "paid" {
                    return self
                        .answer(&qid, "این سفارش قبلاً پرداخت و فعال شده ✅", true)
                        .await;
                }
                return match self.ton_check(oid, None).await {
                    Ok(true) => {}
                    Ok(false) => {
                        self.answer(
                            &qid,
                            "⏳ هنوز پرداختی ثبت نشده است.\nبعد از پرداخت، خودش تأیید می‌شود.",
                            true,
                        )
                        .await
                    }
                    Err(e) => self.answer(&qid, &e, true).await,
                };
            }
            "chk" => {
                let oid: i64 = rest.parse().unwrap_or(0);
                let o = self.order(oid);
                let Some(o) = o else { return };
                if o.1 != uid {
                    return;
                }
                if o.6 == "done" {
                    return self.answer(&qid, "این سفارش قبلاً فعال شده ✅", true).await;
                }
                if o.6 != "waiting" {
                    let why = match o.6.as_str() {
                        "failed" => "این پرداخت انجام نشد.\nدوباره خرید کنید.",
                        "partial" => "این پرداخت ناقص است.\nپشتیبانی پیگیری می‌کند.",
                        "rejected" => "این سفارش رد شده است.",
                        _ => "این سفارش در حال بررسی است.",
                    };
                    return self.answer(&qid, why, true).await;
                }
                if self.settle_gateway(oid).await {
                    return self
                        .edit(chat, mid, "✅ پرداخت تأیید و اشتراک تحویل شد.", None)
                        .await;
                }
                let st = self.order(oid).map(|x| x.6).unwrap_or_default();
                let msg = match st.as_str() {
                    "failed" => "❌ پرداخت ناموفق یا منقضی شد.",
                    "partial" => "⚠️ پرداخت ناقص بود؛ پیام جدا فرستاده شد.",
                    _ => "هنوز پرداختی تأیید نشده است.",
                };
                return self.answer(&qid, msg, true).await;
            }
            "acc" => {
                let id: i64 = rest.parse().unwrap_or(0);
                if let Some(u) = self
                    .app
                    .db
                    .user(id)
                    .filter(|u| u.tg_id == uid || self.admin(uid))
                {
                    return self
                        .edit(
                            chat,
                            mid,
                            &self.account_msg(&u),
                            Some(self.acct_kb(&u, vec![back("my")])),
                        )
                        .await;
                }
                return;
            }
            // renaming is the admin's (an old «rename» button in a customer's chat does nothing)
            "ren" => {
                let id: i64 = rest.parse().unwrap_or(0);
                if !self.admin(uid) {
                    return self
                        .answer(&qid, "تغییر نام فقط از طریق پشتیبانی انجام می‌شود.", true)
                        .await;
                }
                if let Some(u) = self.app.db.user(id) {
                    self.waits
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(uid, Wait::Rename(id));
                    let head = format!("نام فعلی: <b>{}</b>\n\n", esc(&u.username));
                    return self
                        .edit(
                            chat,
                            mid,
                            &self.name_prompt(&head),
                            Some(ik(vec![back(&format!("acc:{}", id))])),
                        )
                        .await;
                }
                return;
            }
            "rbk" => {
                let id: i64 = rest.parse().unwrap_or(0);
                if self.app.db.user(id).filter(|u| u.tg_id == uid).is_none() {
                    return;
                }
                let code = self.back_code();
                let pct = self.personal_code(uid, &code).unwrap_or(0);
                self.pend.lock().unwrap_or_else(|e| e.into_inner()).insert(
                    uid,
                    Pending {
                        kind: "renew".into(),
                        target: id,
                        discount: if pct > 0 { code } else { String::new() },
                        percent: pct,
                        ..Default::default()
                    },
                );
                return self
                    .plans_menu(chat, mid, &format!("rpl:{{}}:{}", id))
                    .await;
            }
            "rnw" => {
                let id: i64 = rest.parse().unwrap_or(0);
                // only the owner (or an admin) renews an account
                if self
                    .app
                    .db
                    .user(id)
                    .filter(|u| u.tg_id == uid || self.admin(uid))
                    .is_none()
                {
                    return;
                }
                self.pend.lock().unwrap_or_else(|e| e.into_inner()).insert(
                    uid,
                    Pending {
                        kind: "renew".into(),
                        target: id,
                        ..Default::default()
                    },
                );
                return self
                    .plans_menu(chat, mid, &format!("rpl:{{}}:{}", id))
                    .await;
            }
            "ap" | "rj" if self.admin(uid) => {
                return self
                    .review(chat, mid, q, head == "ap", rest.parse().unwrap_or(0))
                    .await
            }
            // 3.78: an upgrade of one of the customer's own accounts: the plans of the tiers above with their credit
            "upg" => {
                let id: i64 = rest.parse().unwrap_or(0);
                if !self.db().on("sales_on") {
                    return self.answer(&qid, "فروش فعلاً بسته است.", true).await;
                }
                let Some(u) = self.app.db.user(id).filter(|u| u.tg_id == uid && uid > 0) else {
                    return self.answer(&qid, "این اشتراک پیدا نشد.", true).await;
                };
                match crate::upgrade::quotes(self.db(), &u, now()) {
                    Ok((bs, qs)) => {
                        let (t, kb) = upgrade_menu(&u, &bs, &qs, &self.bt("back"));
                        return self.edit(chat, mid, &t, Some(kb)).await;
                    }
                    Err(e) => return self.answer(&qid, upgrade_why(&e), true).await,
                }
            }
            // upq:<account>:<target plan>: the invoice of that upgrade, then the payment methods
            "upq" => {
                let mut parts = rest.split(':');
                let id: i64 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
                let plan: i64 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
                if !self.db().on("sales_on") {
                    return self.answer(&qid, "فروش فعلاً بسته است.", true).await;
                }
                if let Err(e) = self.start_upgrade(uid, id, plan).await {
                    return self.answer(&qid, upgrade_why(&e), true).await;
                }
                return;
            }
            _ => {}
        }
        if self.admin(uid) {
            self.admin_cb(uid, chat, mid, &d).await;
        }
    }

    async fn plans_menu(&self, chat: i64, mid: i64, pattern: &str) {
        self.plans_menu_sel(chat, mid, pattern, "m", "").await
    }

    /// sel: "m" = category menu (or the flat list when there are no categories), "o" = plans without a category, "<n>" = n-th category.
    /// svc: the tier chosen first ("vip" / "pro" / "basic"); "" = not chosen yet. The customer always picks the
    /// tier first (3.78: the three tiers said in the buy menu's head) and then sees only its plans.
    async fn plans_menu_sel(&self, chat: i64, mid: i64, pattern: &str, sel: &str, svc: &str) {
        let mut list: Vec<Plan> = self.plans(true).into_iter().map(|x| x.0).collect();
        let mode = if pattern == "pl" {
            "b".to_string()
        } else {
            format!("r{}", pattern.rsplit(':').next().unwrap_or("0"))
        };
        let renew: i64 = if pattern == "pl" {
            0
        } else {
            pattern
                .rsplit(':')
                .next()
                .and_then(|x| x.parse().ok())
                .unwrap_or(0)
        };
        let on_sale: Vec<&(&str, &str, &str, &str)> = SERVICES
            .iter()
            .filter(|s| list.iter().any(|p| p.service == s.0))
            .collect();
        let back_lbl = self.bt("back");
        // a renewal lists only the plans of its account's tier (a trial, made full by a purchase, any)
        let own = self
            .db()
            .user(renew)
            .filter(|u| renew > 0 && u.notes != "trial")
            .map(|u| u.tier().as_str());
        // only one tier on sale: «خرید اشتراک» opens straight on its plans (no tier menu in between)
        let single = on_sale.len() == 1 || own.is_some();
        let svc = match own {
            Some(t) => t,
            None if single => on_sale[0].0,
            None => svc,
        };
        if own.is_some() && !on_sale.iter().any(|s| s.0 == svc) {
            return self
                .edit(
                    chat,
                    mid,
                    "⚠️ <b>الان پلنی برای تمدید این سرویس نیست</b>\n\n▫️ به پشتیبانی پیام دهید.",
                    Some(ik(vec![vec![b(&back_lbl, "home")]])),
                )
                .await;
        }
        if svc.is_empty() || !on_sale.iter().any(|s| s.0 == svc) {
            if on_sale.is_empty() {
                return self
                    .edit(
                        chat,
                        mid,
                        "⛔️ <b>الان پلنی برای فروش نیست</b>",
                        Some(ik(vec![vec![b(&back_lbl, "home")]])),
                    )
                    .await;
            }
            // 3.79: the head says the three tiers; one full-width button a tier (V2Ray, PRO, VIP; no price on it so
            // a phone never cuts it), then the mini app's shop, then back. The custom plan lives only inside a tier
            // (locked to it), never here.
            let mut rows: Kb = vec![];
            for s in &on_sale {
                rows.push(vec![b(s.2, &format!("psv:{}:{}", mode, s.1))]);
            }
            if let Some(r) = self.shop_row(renew, "") {
                rows.push(r);
            }
            rows.push(vec![b(&back_lbl, "home")]);
            return self
                .edit(chat, mid, &self.tx("txt_cats"), Some(ik(rows)))
                .await;
        }
        list.retain(|p| p.service == svc);
        // an old message's category button (pcat:<mode>:<n>:<service>) still lists that category's plans
        let mut cats: Vec<(i64, String)> = vec![];
        for p in list.iter() {
            if p.category.is_empty() {
                continue;
            }
            if let Some(i) = cats.iter().position(|c| c.1 == p.category) {
                if p.days < cats[i].0 {
                    cats[i].0 = p.days;
                }
            } else {
                cats.push((p.days, p.category.clone()));
            }
        }
        cats.sort();
        if sel == "o" {
            list.retain(|p| p.category.is_empty());
        } else if let Some(c) = sel.parse::<usize>().ok().and_then(|i| cats.get(i)) {
            let want = c.1.clone();
            list.retain(|p| p.category == want);
        }
        let back_to = if single {
            "home".to_string()
        } else {
            format!("psv:{}", mode)
        };
        // ordered by duration, then volume, then users, then price
        list.sort_by(|x, y| {
            (x.days, x.gb, x.conns, x.toman)
                .partial_cmp(&(y.days, y.gb, y.conns, y.toman))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        // the header says what the service is; the plans are only on their buttons (one a row), never repeated
        // in the text
        let offer = if pattern == "pl" {
            self.offer(chat).0
        } else {
            0
        };
        let offer_line = if offer > 0 {
            format!("🎁 تخفیف خرید اول: <b>{}</b>\n", pct_fa(offer))
        } else {
            String::new()
        };
        // the running campaigns, one line each
        let offer_line = crate::campaign::shown(&self.app, now())
            .iter()
            .filter(|k| k["applies"] == "all" || (k["applies"] == "new") == (pattern == "pl"))
            .map(|k| {
                format!(
                    "{} <b>{}</b>: {}\n",
                    k["sign"].as_str().unwrap_or("🎉"),
                    esc(k["title"].as_str().unwrap_or("")),
                    k["gives"].as_str().unwrap_or("")
                )
            })
            .collect::<String>()
            + &offer_line;
        let head = tier_head(&self.app, svc);
        let title = format!(
            "{}\n\n{}{}👇 پلن خود را انتخاب کنید:",
            head,
            offer_line,
            if offer_line.is_empty() { "" } else { "\n" }
        );
        let mut rows: Kb = vec![];
        for p in list.iter() {
            let data = if pattern.contains("{}") {
                pattern.replace("{}", &p.id.to_string())
            } else {
                format!("{}:{}", pattern, p.id)
            };
            rows.push(vec![b(&plan_button(p, p.toman), &data)]);
        }
        if single {
            if let Some(r) = self.shop_pair(renew, svc) {
                rows.push(r);
            }
        } else if let Some(r) = self.shop_row(renew, svc) {
            rows.push(r);
        }
        if rows.is_empty() {
            return self
                .edit(
                    chat,
                    mid,
                    "⛔️ <b>الان پلنی برای فروش نیست</b>",
                    Some(ik(vec![vec![b(&back_lbl, &back_to)]])),
                )
                .await;
        }
        rows.push(vec![b(&back_lbl, &back_to)]);
        self.edit(chat, mid, &title, Some(ik(rows))).await;
    }

    /// The plan with its payment methods; true when the customer got it
    async fn show_plan(&self, chat: i64, mid: Option<i64>, uid: i64, pid: i64) -> bool {
        let Some(p) = self.plan_on_sale(pid) else {
            return false;
        };
        let pe = self
            .pend
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&uid)
            .cloned()
            .unwrap_or_default();
        let (t, u, deal) = self.price(uid, &p, &pe);
        let mut methods: Vec<(String, String)> = vec![];
        for (m, k) in [
            ("card", "pay_card"),
            ("zp", "pay_zp"),
            ("ton", "pay_ton"),
            ("stars", "pay_stars"),
            ("np", "pay_np"),
            ("wallet", "pay_wallet"),
        ] {
            if self.method_ok(m, t, u) {
                methods.push(b(&self.bt(k), &format!("pay:{}", m)));
            }
        }
        let mut rows: Kb = grid(methods, 2);
        // no discount code on an upgrade (its price is an invoice)
        if pe.discount.is_empty() && !crate::upgrade::fresh(&p.category) {
            rows.push(vec![b(&self.bt("disc"), "disc")]);
        }
        rows.push(vec![b(&self.bt("back"), "home")]);
        // the same price in TON and in Stars, at today's rate (when those are offered)
        let (ton_on, stars_on) = (self.method_ok("ton", t, u), self.method_ok("stars", t, u));
        let mut crypto = String::new();
        if ton_on || stars_on {
            if let Some(r) = crate::pay::rates(&self.app).await {
                // each on its own line, the amount isolated left to right (never «0.458 TON 33»)
                if let Some(nano) = crate::pay::ton_nano(t, &r).filter(|_| ton_on) {
                    crypto.push_str(&format!(
                        "\n💎 معادل: <b>{}</b>",
                        ltr(&format!("{} TON", crate::pay::ton_text(nano)))
                    ));
                }
                if stars_on {
                    crypto.push_str(&format!(
                        "\n⭐️ معادل: <b>{}</b>",
                        ltr(&format!(
                            "{} Stars",
                            crate::pay::stars_for(t, &r, crate::pay::star_usd(self.db()))
                        ))
                    ));
                }
            }
        }
        // 3.78: an upgrade's transparent invoice: the plan's price, the trade-in credit, what is paid, the fresh period
        if crate::upgrade::fresh(&p.category) {
            let credit = (p.old_toman - p.toman).max(0);
            let txt = page(
                "⬆️ فاکتور ارتقا",
                &[
                    &plan_facts(&p),
                    &format!(
                        "💰 قیمت پلن: <b>{}</b>\n🎁 اعتبار اشتراک فعلی: <b>{}</b>\n✅ قابل پرداخت: <b>{}</b>{}",
                        toman(p.old_toman.max(p.toman)),
                        ltr(&format!("-{}", toman(credit))),
                        toman(t),
                        crypto
                    ),
                    "🔄 دوره و حجم از نو شروع می‌شود؛ لینک و کد همان می‌ماند.",
                    "👇 روش پرداخت را انتخاب کنید:",
                ],
            );
            return self
                .edit_ok(chat, mid.unwrap_or(0), &txt, Some(ik(rows)))
                .await;
        }
        // which account a renewal is for
        let whose = if pe.kind == "renew" && pe.target > 0 {
            self.db()
                .user(pe.target)
                .map(|u| format!("{}\n", fact("اشتراک", &ltr(&esc(&u.username)))))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let list = p.old_toman.max(p.toman);
        let price = format!(
            "💰 مبلغ: {}<b>{}</b>{}{}",
            if list > t {
                format!("<s>{}</s> ", toman(list))
            } else {
                String::new()
            },
            toman(t),
            if u > 0.0 {
                format!("\n💵 معادل: <b>{}</b>", ltr(&format!("{}$", u)))
            } else {
                String::new()
            },
            crypto,
        );
        let mut got: Vec<String> = match deal.key.as_str() {
            "" => vec![],
            "offer" => vec![format!("🎁 تخفیف خرید اول: <b>{}</b>", pct_fa(deal.pct))],
            k if k.starts_with("camp:") => {
                let mut v = vec![format!(
                    "🎉 {}: <b>{} تخفیف</b>",
                    esc(&deal.title),
                    pct_fa(deal.pct)
                )];
                // the code that was typed gives less: it stays unspent
                if !pe.discount.is_empty() {
                    v.push("🎟 کد شما کمتر بود و مصرف نمی‌شود.".into());
                }
                v
            }
            _ => vec![format!("🎟 کد تخفیف: <b>{}</b>", pct_fa(deal.pct))],
        };
        if deal.bonus > 0 {
            got.push(format!("🎉 {}", esc(&deal.bonus_text)));
        }
        let txt = page(
            if pe.kind == "renew" {
                "🧾 فاکتور تمدید"
            } else {
                "🧾 فاکتور خرید"
            },
            &[
                &format!("{}{}", whose, plan_facts(&p)),
                &price,
                &got.join("\n"),
                "👇 روش پرداخت را انتخاب کنید:",
            ],
        );
        self.edit_ok(chat, mid.unwrap_or(0), &txt, Some(ik(rows)))
            .await
    }

    /// The shop for a new purchase: sales open, the customer's name known, then the plans
    async fn open_shop(&self, uid: i64, chat: i64, mid: i64) {
        if self.sales_closed(uid) {
            return self
                .edit(
                    chat,
                    mid,
                    SALES_CLOSED,
                    Some(ik(vec![vec![b(&self.bt("back"), "home")]])),
                )
                .await;
        }
        if self.needs_name(uid) {
            let (t, kb) = self.name_ask(uid, "buy");
            return self.edit(chat, mid, &t, Some(kb)).await;
        }
        self.pend.lock().unwrap_or_else(|e| e.into_inner()).insert(
            uid,
            Pending {
                kind: "new".into(),
                ..Default::default()
            },
        );
        self.plans_menu(chat, mid, "pl").await
    }

    /// 3.89: the Kanki app handed a renewal to the bot (`/start rn_<token>`): the token is taken once (it proves the
    /// app holds that account's code) and the chat opens on that account's renewal plans; the customer picks the plan
    /// and pays with any way the bot has. The account need not be this Telegram user's own: paying for a renewal only
    /// adds to it, and its ownership never changes.
    async fn renew_intent(&self, uid: i64, chat: i64, token: &str) {
        let home = Some(ik(vec![vec![b(&self.bt("home"), "home")]]));
        if self.sales_closed(uid) {
            return self.edit(chat, 0, SALES_CLOSED, home).await;
        }
        let Some((target, offer)) = crate::appapi::take_renew(&self.app, token) else {
            return self.edit(chat, 0, "⚠️ <b>این لینک تمدید دیگر معتبر نیست</b>\n\n▫️ در اپلیکیشن دوباره «تمدید اشتراک» را بزنید.", home).await;
        };
        if self.db().user(target).is_none() {
            return self
                .edit(
                    chat,
                    0,
                    "⚠️ <b>این اشتراک دیگر وجود ندارد</b>\n\n▫️ به پشتیبانی پیام دهید.",
                    home,
                )
                .await;
        }
        self.pend.lock().unwrap_or_else(|e| e.into_inner()).insert(
            uid,
            Pending {
                kind: "renew".into(),
                target,
                app: true,
                percent: offer,
                intent: token.to_string(),
                ..Default::default()
            },
        );
        self.plans_menu(chat, 0, &format!("rpl:{{}}:{}", target))
            .await
    }

    async fn pay(&self, uid: i64, chat: i64, mid: i64, method: &str) {
        let pe = self
            .pend
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&uid)
            .cloned();
        let Some(pe) = pe else { return };
        let Some(p) = self.plan_on_sale(pe.plan) else {
            return;
        };
        if !self.plan_fits(&p, &pe) {
            return self
                .edit(
                    chat,
                    mid,
                    "⚠️ <b>این پلن برای این خرید نیست</b>\n\n▫️ دوباره «خرید اشتراک» را بزنید.",
                    Some(ik(vec![vec![b("⬅️ بازگشت", "home")]])),
                )
                .await;
        }
        if !self.discount_still_ok(uid, &pe) {
            return self.discount_gone(uid, chat, &pe).await;
        }
        let home = Some(ik(vec![vec![b("⬅️ بازگشت", "home")]]));
        if let Some(why) = self.quote_problem(p.id) {
            return self.edit(chat, mid, &why, home).await;
        }
        let (t, u, deal) = self.price(uid, &p, &pe);
        let db = self.db();
        // an old button (the method was switched off or the plan has no price for it since)
        if !self.method_ok(method, t, u) {
            return self
                .edit(
                    chat,
                    mid,
                    "⚠️ <b>این روش پرداخت الان فعال نیست</b>\n\n▫️ روش دیگری انتخاب کنید.",
                    home,
                )
                .await;
        }
        let quoted = Quoted {
            pe: pe.clone(),
            toman: t,
            usd: u,
            deal: deal.clone(),
            at: now(),
        };
        match method {
            "card" => {
                self.waits
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(uid, Wait::Receipt("card".into(), Box::new(quoted)));
                let no = card_digits(&db.get("card_number"));
                self.edit(
                    chat,
                    mid,
                    &page(
                        "💳 کارت به کارت",
                        &[
                            &format!("💰 مبلغ: <b>{}</b>", toman(t)),
                            &format!(
                                "▫️ شماره کارت:\n<code>{}</code>\n{}",
                                esc(&no),
                                fact("به نام", &esc(&db.get("card_holder")))
                            ),
                            "📸 بعد از واریز، عکس رسید را همین‌جا بفرستید.",
                        ],
                    ),
                    Some(ik(vec![
                        vec![b("📋 کپی شماره کارت", &format!("copy:{}", no))],
                        vec![b(&self.bt("back"), "home")],
                    ])),
                )
                .await;
            }
            "wallet" => {
                self.waits
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(uid, Wait::Receipt("wallet".into(), Box::new(quoted)));
                // with automatic TON on, TON is paid there (checked on the chain), not by a receipt here
                let ton = if db.on("ton_on") {
                    String::new()
                } else {
                    db.get("ton_address").trim().to_string()
                };
                let usdt = db.get("usdt_address").trim().to_string();
                let mut txt = page(
                    "💰 کیف پول ارزی",
                    &[&format!("💵 مبلغ: <b>{}</b>", ltr(&format!("{}$", u)))],
                );
                let mut rows: Kb = vec![];
                if !ton.is_empty() {
                    // the amount in TON at today's price (when the price can be read), for a ready Tonkeeper link
                    match ton_usd(&self.app).await {
                        Some(rate) if rate > 0.0 => {
                            let amount = ((u / rate) * 1000.0).ceil() / 1000.0;
                            txt.push_str(&format!(
                                "\n\n💎 <b>TON</b>\n▫️ مقدار: <b>{}</b>\n▫️ آدرس:\n<code>{}</code>",
                                ltr(&format!("{} TON", amount)),
                                esc(&ton)
                            ));
                            rows.push(vec![b(
                                "💎 پرداخت با Tonkeeper",
                                &format!(
                                    "url:https://app.tonkeeper.com/transfer/{}?amount={}",
                                    ton,
                                    (amount * 1e9).round() as u64
                                ),
                            )]);
                        }
                        _ => txt.push_str(&format!(
                            "\n\n💎 <b>TON</b>\n▫️ آدرس:\n<code>{}</code>",
                            esc(&ton)
                        )),
                    }
                }
                if !usdt.is_empty() {
                    txt.push_str(&format!(
                        "\n\n💵 <b>USDT · TRC20</b>\n▫️ مقدار: <b>{} USDT</b>\n▫️ آدرس:\n<code>{}</code>",
                        u,
                        esc(&usdt)
                    ));
                }
                let extra = db.get("wallet_text");
                if !extra.trim().is_empty() {
                    txt.push_str(&format!("\n\n{}", esc(&extra)));
                }
                txt.push_str("\n\n📸 بعد از پرداخت، عکس رسید یا TXID را همین‌جا بفرستید.");
                rows.push(vec![b("⬅️ بازگشت", "home")]);
                self.edit(chat, mid, &txt, Some(ik(rows))).await;
            }
            "ton" => self.ton_start(uid, chat, mid, &p, &pe, (t, &deal)).await,
            "stars" => self.stars_start(uid, chat, mid, &p, &pe, (t, &deal)).await,
            "np" => {
                let coins: Vec<(String, String)> = db
                    .get("np_coins")
                    .split(',')
                    .filter(|c| !c.trim().is_empty())
                    .map(|c| b(&c.trim().to_uppercase(), &format!("npc:{}", c.trim())))
                    .collect();
                let mut rows = grid(coins, 3);
                rows.push(vec![b("⬅️ بازگشت", "home")]);
                self.edit(
                    chat,
                    mid,
                    "🪙 <b>درگاه ارزی</b>\n\n👇 ارز پرداخت را انتخاب کنید:",
                    Some(ik(rows)),
                )
                .await;
            }
            "zp" => {
                let oid = match self.new_order(
                    uid,
                    &p,
                    &pe,
                    &deal,
                    "zp",
                    &t.to_string(),
                    "waiting",
                    "",
                    &Proof::default(),
                ) {
                    Ok(oid) => oid,
                    Err(why) => return self.edit(chat, mid, &why, home).await,
                };
                let cb = {
                    let c = db.get("zp_callback");
                    if c.is_empty() {
                        origin(&self.app)
                    } else {
                        c
                    }
                };
                let r = self.http.post("https://payment.zarinpal.com/pg/v4/payment/request.json").json(&json!({
                    "merchant_id": db.get("zp_merchant"), "amount": t * 10, "callback_url": cb, "description": format!("order {}", oid)
                })).send().await;
                let auth = match r {
                    Ok(r) => r
                        .json::<Value>()
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|v| {
                            v["data"]["authority"]
                                .as_str()
                                .map(|s| s.to_string())
                                .ok_or_else(|| format!("no authority: {}", v["errors"]))
                        }),
                    Err(e) => Err(e.to_string()),
                }
                .and_then(|a| self.order_ref(oid, &a).map(|()| a));
                let auth = match auth {
                    Ok(a) => a,
                    Err(e) => {
                        self.order_failed(oid, &e);
                        return self
                            .edit(chat, mid, "⚠️ <b>درگاه پرداخت جواب نداد</b>\n\n▫️ چند دقیقه بعد دوباره امتحان کنید.", home)
                            .await;
                    }
                };
                self.edit(
                    chat,
                    mid,
                    &page(
                        "🏦 درگاه بانکی",
                        &[
                            &format!("💰 مبلغ: <b>{}</b>", toman(t)),
                            "1️⃣ «پرداخت» را بزنید\n2️⃣ بعد از پرداخت، «بررسی پرداخت» را بزنید",
                        ],
                    ),
                    Some(ik(vec![
                        vec![b(
                            "💳 پرداخت",
                            &format!("url:https://payment.zarinpal.com/pg/StartPay/{}", auth),
                        )],
                        vec![b("🔍 بررسی پرداخت", &format!("chk:{}", oid))],
                    ])),
                )
                .await;
            }
            _ => {}
        }
    }

    async fn np_start(&self, uid: i64, chat: i64, mid: i64, coin: &str) {
        let pe = self
            .pend
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&uid)
            .cloned();
        let Some(pe) = pe else { return };
        let Some(p) = self.plan_on_sale(pe.plan) else {
            return;
        };
        if !self.plan_fits(&p, &pe) {
            return self
                .edit(
                    chat,
                    mid,
                    "⚠️ <b>این پلن برای این خرید نیست</b>\n\n▫️ دوباره «خرید اشتراک» را بزنید.",
                    Some(ik(vec![vec![b("⬅️ بازگشت", "home")]])),
                )
                .await;
        }
        if !self.discount_still_ok(uid, &pe) {
            return self.discount_gone(uid, chat, &pe).await;
        }
        let (t, usd, deal) = self.price(uid, &p, &pe);
        let home = Some(ik(vec![vec![b("⬅️ بازگشت", "home")]]));
        // an old button: the method switched off since, or a coin that is not offered (any text can come in a button)
        if !self.method_ok("np", t, usd) {
            return self
                .edit(
                    chat,
                    mid,
                    "⚠️ <b>این روش پرداخت الان فعال نیست</b>\n\n▫️ روش دیگری انتخاب کنید.",
                    home,
                )
                .await;
        }
        if !self
            .db()
            .get("np_coins")
            .split(',')
            .any(|c| !c.trim().is_empty() && c.trim() == coin)
        {
            return self
                .edit(
                    chat,
                    mid,
                    "⚠️ <b>این ارز الان فعال نیست</b>\n\n▫️ ارز دیگری انتخاب کنید.",
                    home,
                )
                .await;
        }
        let oid = match self.new_order(
            uid,
            &p,
            &pe,
            &deal,
            "np",
            &usd.to_string(),
            "waiting",
            "",
            &Proof::default(),
        ) {
            Ok(oid) => oid,
            Err(why) => return self.edit(chat, mid, &why, home).await,
        };
        let r = self.http.post("https://api.nowpayments.io/v1/payment").header("x-api-key", self.db().get("np_key")).json(&json!({
            "price_amount": usd, "price_currency": "usd", "pay_currency": coin, "order_id": oid.to_string(), "order_description": format!("order {}", oid)
        })).send().await;
        let v = match r {
            Ok(r) => r.json::<Value>().await.map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        let started = v.and_then(|v| {
            let pid = v["payment_id"]
                .as_i64()
                .map(|x| x.to_string())
                .or_else(|| v["payment_id"].as_str().map(|s| s.to_string()))
                .ok_or_else(|| format!("no payment id: {}", v["message"]))?;
            self.order_ref(oid, &pid)?;
            Ok(v)
        });
        let v = match started {
            Ok(v) => v,
            Err(e) => {
                self.order_failed(oid, &e);
                return self
                    .edit(
                        chat,
                        mid,
                        "⚠️ <b>درگاه ارزی جواب نداد</b>\n\n▫️ چند دقیقه بعد دوباره امتحان کنید.",
                        home,
                    )
                    .await;
            }
        };
        self.edit(chat, mid, &format!(
            "🪙 <b>درگاه ارزی</b>\n\n▫️ مقدار دقیق: <b>{}</b>\n▫️ آدرس:\n<code>{}</code>\n\n✅ بعد از تأیید شبکه، اشتراک خودکار فعال می‌شود.",
            ltr(&format!("{} {}", v["pay_amount"], esc(&coin.to_uppercase()))), esc(v["pay_address"].as_str().unwrap_or(""))),
            Some(ik(vec![vec![b("🔍 بررسی پرداخت", &format!("chk:{}", oid))]]))).await;
    }

    // ============================================================ TON and Stars (checked, never by hand)

    /// Today's rate in one line, for the buyer: why the amount is what it is
    fn rate_line(r: &crate::pay::Rates) -> String {
        // Tehran time (UTC+3:30, no daylight saving since 2022)
        let (_, _, _, h, m, _) = crate::util::civil(r.at + 12600);
        let hm = format!("{:02}:{:02}", h, m);
        format!(
            "📊 هر {} ≈ <b>{} تومان</b>\n🕒 ساعت {}",
            ltr("TON"),
            crate::pay::group(r.ton_toman()),
            ltr(&hm)
        )
    }

    /// An order paid in TON: a fixed amount at today's price and a comment of its own, so its payment is found
    /// on the chain without a receipt; the bot then checks every 20 seconds (and when the customer asks)
    async fn ton_start(
        &self,
        uid: i64,
        chat: i64,
        mid: i64,
        p: &Plan,
        pe: &Pending,
        (t, deal): (i64, &crate::campaign::Deal),
    ) {
        let home = Some(ik(vec![vec![b(&self.bt("back"), "home")]]));
        let Some(r) = crate::pay::rates(&self.app).await else {
            return self
                .edit(
                    chat,
                    mid,
                    "⚠️ <b>قیمت TON الان در دسترس نیست</b>\n\n▫️ روش دیگری انتخاب کنید.",
                    home,
                )
                .await;
        };
        let addr = self.db().get("ton_address").trim().to_string();
        let Some(nano) = crate::pay::ton_nano(t, &r) else {
            return self
                .edit(
                    chat,
                    mid,
                    "⚠️ <b>قیمت TON الان در دسترس نیست</b>\n\n▫️ روش دیگری انتخاب کنید.",
                    home,
                )
                .await;
        };
        let oid = match self.new_order(
            uid,
            p,
            pe,
            deal,
            "ton",
            &t.to_string(),
            "waiting",
            "",
            &Proof::default(),
        ) {
            Ok(oid) => oid,
            Err(why) => return self.edit(chat, mid, &why, home).await,
        };
        let memo = format!("KANKI-{}-{}", oid, crate::util::rand_digits(4));
        if let Err(e) = self.order_ref(oid, &format!("{} {}", memo, nano)) {
            self.order_failed(oid, &e);
            return self
                .edit(
                    chat,
                    mid,
                    "⚠️ <b>سفارش ثبت نشد</b>\n\n▫️ چند لحظه بعد دوباره امتحان کنید.",
                    home,
                )
                .await;
        }
        self.waits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(uid, Wait::TonTx(oid));
        let ton = crate::pay::ton_text(nano);
        let txt = page(
            "💎 پرداخت با TON",
            &[
                &[
                    fact("سفارش", &ltr(&format!("#{}", oid))),
                    fact("مبلغ", &ltr(&format!("{} TON", ton))),
                    fact("معادل", &toman(t)),
                ]
                .join("\n"),
                &format!(
                    "👛 آدرس کیف پول:\n{}",
                    ltr(&format!("<code>{}</code>", esc(&addr)))
                ),
                &format!(
                    "📝 کامنت (<b>حتماً وارد کنید</b>):\n{}",
                    ltr(&format!("<code>{}</code>", memo))
                ),
                "✅ بعد از پرداخت، اشتراک خودکار فعال می‌شود.\n⏱ این مبلغ تا 2 ساعت معتبر است.",
            ],
        );
        let link = format!(
            "url:https://app.tonkeeper.com/transfer/{}?amount={}&text={}",
            addr, nano, memo
        );
        self.edit(
            chat,
            mid,
            &txt,
            Some(ik(vec![
                vec![b("💎 پرداخت با Tonkeeper", &link)],
                vec![b("🔍 بررسی پرداخت", &format!("tchk:{}", oid))],
                vec![b(&self.bt("back"), "home")],
            ])),
        )
        .await;
    }

    /// A transaction hash already used for an order (one payment pays one order)
    fn tx_used(&self, hash: &str) -> bool {
        // 3.70: every used payment has its permanent row in `pay_tx`; the hash is also the last word of a paid
        // order's ref (orders from before; instr: no LIKE wildcards in a payment id). A read error counts as used.
        // a TON hash under its hex key or the base64 older rows kept; a Stars charge id is the same in both. Only a
        // paid order's ref counts: a claim waiting for an admin does not hold the payment (see `decide`)
        let (key, old) = crate::pay::tx_forms(hash);
        self.db().with(|c| {
            let ledger = c.query_row("SELECT COUNT(*) FROM pay_tx WHERE id IN (?1,?2)", [&key, &old], |r| r.get::<_, i64>(0)).unwrap_or(1);
            let refs = c.query_row("SELECT COUNT(*) FROM orders WHERE method IN ('ton','stars') AND status IN ('paid','approved','done','error') AND (instr(ref || ' ', ' ' || ?1 || ' ')>0 OR instr(ref || ' ', ' ' || ?2 || ' ')>0)",
                [&key, &old], |r| r.get::<_, i64>(0)).unwrap_or(1);
            ledger + refs
        }) > 0
    }

    /// Order `oid` moves from `waiting` to `to` with payment `pay_id` (method `method`) recorded as used, both in one
    /// transaction: false when the order is no longer waiting or the payment already paid another order
    fn claim_payment(
        &self,
        oid: i64,
        to: &str,
        rf: &str,
        method: &str,
        pay_id: &str,
    ) -> Result<bool, String> {
        self.db()
            .immediate(|c| {
                let n = c
                    .execute(
                        "UPDATE orders SET status=?1, ref=?2 WHERE id=?3 AND status='waiting'",
                        rusqlite::params![to, rf, oid],
                    )
                    .map_err(sqlerr)?;
                if n != 1 {
                    return Ok(false);
                }
                if !crate::db::txn::use_payment(c, pay_id, method, oid)? {
                    // rolls the status back as well
                    return Err("payment already used".into());
                }
                Ok(true)
            })
            .or_else(|e| {
                if e == "payment already used" {
                    Ok(false)
                } else {
                    Err(e)
                }
            })
    }

    /// (memo, nanoTON, created) of a TON order that is still waiting for its payment
    fn ton_order(&self, oid: i64) -> Option<(i64, String, u128, i64)> {
        let (tg, method, status, rf, created): (i64, String, String, String, i64) =
            self.db().with(|c| {
                c.query_row(
                    "SELECT tg_id,method,status,ref,COALESCE(created,0) FROM orders WHERE id=?1",
                    [oid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .ok()
            })?;
        if method != "ton" || status != "waiting" {
            return None;
        }
        let mut w = rf.split_whitespace();
        let memo = w.next()?.to_string();
        let nano: u128 = w.next()?.parse().ok()?;
        Some((tg, memo, nano, created))
    }

    /// Settles a TON order with a payment found on the chain: delivered when it is its own (its comment), not
    /// used before, at least the amount and within the 2 hours of its price; a late or short payment goes to the
    /// admins to decide. Ok(true) = delivered.
    async fn ton_settle(
        &self,
        oid: i64,
        tx: &crate::pay::TonIn,
        by_comment: bool,
    ) -> Result<bool, String> {
        let Some((tg, memo, need, created)) = self.ton_order(oid) else {
            return Err("این سفارش دیگر منتظر پرداخت نیست.".into());
        };
        if self.tx_used(&tx.hash) {
            return Err("این تراکنش قبلاً برای یک سفارش استفاده شده.".into());
        }
        let late = tx.at > created + 7200;
        let short = tx.nano < need;
        let early = tx.at < created - 120;
        if by_comment && !late && !short && !early {
            // one call only gets past this (the watcher and the button can find it at the same moment)
            if !self.claim_payment(
                oid,
                "paid",
                &format!("{} {} {}", memo, need, tx.hash),
                "ton",
                &tx.hash,
            )? {
                return Ok(false);
            }
            self.waits
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&tg);
            self.edit_ok(
                tg,
                0,
                &format!(
                    "✅ <b>پرداخت شما رسید</b>\n\n▫️ مبلغ: <b>{} TON</b>\n▫️ سفارش: <b>#{}</b>\n\n⏳ اشتراک در حال ساخت است…",
                    crate::pay::ton_text(tx.nano as u64),
                    oid
                ),
                None,
            )
            .await;
            self.fulfill(oid).await;
            return Ok(true);
        }
        if early {
            return Err("این تراکنش قبل از ثبت این سفارش انجام شده.".into());
        }
        // a real payment into the wallet that does not fit this order by itself: the admins decide
        let why = if !by_comment {
            "بدون کامنت سفارش"
        } else if short {
            "کمتر از مبلغ سفارش"
        } else {
            "بعد از 2 ساعت (قیمت قدیمی)"
        };
        // 3.85: only named in the order; the payment is taken as used when an admin approves it (`review`), so an
        // unverified claim never blocks the order the money was really for
        let marked = self.db().exec(
            "UPDATE orders SET status='pending', ref=?1 WHERE id=?2 AND status='waiting'",
            &[&format!("{} {} {}", memo, need, tx.hash), &oid],
        )?;
        if marked != 1 {
            return Ok(false);
        }
        self.waits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&tg);
        let hash_hex = tx.hash.clone();
        let cap = format!("🧾 <b>سفارش #{} · TON</b> ({})\n👤 <code>{}</code>\n💎 رسیده: <b>{} TON</b> · لازم: {} TON\n📝 کامنت: <code>{}</code> (باید: <code>{}</code>)\n🔗 https://tonviewer.com/transaction/{}",
            oid, why, tg, crate::pay::ton_text(tx.nano as u64), crate::pay::ton_text(need as u64), esc(&tx.comment), memo, hash_hex);
        self.notify_order(
            oid,
            &cap,
            ik(vec![vec![
                b("✅ تأیید", &format!("ap:{}", oid)),
                b("❌ رد", &format!("rj:{}", oid)),
            ]]),
            None,
        )
        .await;
        self.send(
            tg,
            &format!(
                "👀 <b>پرداخت شما دیده شد</b>\n\n▫️ سفارش: <b>#{}</b>\n▫️ وضعیت: <b>{}</b>\n\n⏳ پشتیبانی آن را بررسی و تأیید می‌کند.",
                oid, why
            ),
            None,
        )
        .await;
        Ok(false)
    }

    /// The payment of a TON order among the wallet's last ones: its exact comment, never one already used, a full
    /// one before a short one (a short one goes to the admins)
    fn pick_ton<'a>(
        &self,
        list: &'a [crate::pay::TonIn],
        memo: &str,
        need: u128,
    ) -> Option<&'a crate::pay::TonIn> {
        let mine: Vec<&crate::pay::TonIn> = list
            .iter()
            .filter(|t| crate::pay::same_memo(&t.comment, memo) && !self.tx_used(&t.hash))
            .collect();
        mine.iter()
            .find(|t| t.nano >= need)
            .or_else(|| mine.first())
            .copied()
    }

    /// Looks for the payment of one TON order: by its comment among the wallet's last payments, then (when the
    /// customer sent one) by the transaction's hash. Ok(true) delivered, Ok(false) not found yet.
    async fn ton_check(&self, oid: i64, hash: Option<&str>) -> Result<bool, String> {
        let Some((_, memo, need, created)) = self.ton_order(oid) else {
            return Err("این سفارش دیگر منتظر پرداخت نیست.".into());
        };
        let addr = self.db().get("ton_address");
        let list = crate::pay::recent(&self.app, &addr, created - 120)
            .await
            .map_err(|_| "شبکه‌ی TON جواب نداد.\nچند ثانیه بعد دوباره امتحان کنید.".to_string())?;
        if let Some(tx) = self.pick_ton(&list, &memo, need) {
            return self.ton_settle(oid, tx, true).await;
        }
        let Some(h) = hash else { return Ok(false) };
        match crate::pay::by_hash(&self.app, &addr, h).await {
            Ok(Some(tx)) if crate::pay::same_memo(&tx.comment, &memo) => {
                self.ton_settle(oid, &tx, true).await
            }
            // a payment with another order's comment belongs to that order
            Ok(Some(tx))
                if !tx.comment.trim().is_empty()
                    && tx.comment.to_uppercase().starts_with("KANKI-") =>
            {
                Err("این تراکنش با کامنت سفارش دیگری است.".into())
            }
            Ok(Some(tx)) => self.ton_settle(oid, &tx, false).await,
            Ok(None) => Err("این تراکنش پیدا نشد.\nچند ثانیه بعد دوباره بفرستید.".into()),
            Err(_) => Err("شبکه‌ی TON جواب نداد.\nچند ثانیه بعد دوباره امتحان کنید.".into()),
        }
    }

    /// Every 20 seconds while a TON order waits (up to 3 hours): one read of the wallet settles them all
    async fn ton_watch(&self) {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(20)).await;
            if crate::migrate::frozen() {
                continue;
            }
            let ids: Vec<(i64, i64)> = match self.db().rows("SELECT id,created FROM orders WHERE method='ton' AND status='waiting' AND created>?1",
                [now() - 3 * 3600], |r| Ok((r.get(0)?, r.get(1)?))) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("bot: waiting TON orders not read: {}", e);
                    continue;
                }
            };
            let Some(since) = ids.iter().map(|x| x.1).min() else {
                continue;
            };
            let Ok(list) =
                crate::pay::recent(&self.app, &self.db().get("ton_address"), since - 120).await
            else {
                continue;
            };
            let ids: Vec<i64> = ids.into_iter().map(|x| x.0).collect();
            for oid in ids {
                let Some((_, memo, need, _)) = self.ton_order(oid) else {
                    continue;
                };
                if let Some(tx) = self.pick_ton(&list, &memo, need) {
                    if let Err(e) = self.ton_settle(oid, tx, true).await {
                        eprintln!("bot: TON order {} not settled: {}", oid, e);
                    }
                }
            }
        }
    }

    /// An order paid in Telegram Stars: Telegram's own invoice; the account is made only when Telegram reports
    /// the payment done (successful_payment), never when the button is tapped
    async fn stars_start(
        &self,
        uid: i64,
        chat: i64,
        mid: i64,
        p: &Plan,
        pe: &Pending,
        (t, deal): (i64, &crate::campaign::Deal),
    ) {
        let home = Some(ik(vec![vec![b(&self.bt("back"), "home")]]));
        let Some(r) = crate::pay::rates(&self.app).await else {
            return self
                .edit(
                    chat,
                    mid,
                    "⚠️ <b>قیمت استارز الان در دسترس نیست</b>\n\n▫️ روش دیگری انتخاب کنید.",
                    home,
                )
                .await;
        };
        let su = crate::pay::star_usd(self.db());
        let n = crate::pay::stars_for(t, &r, su);
        let oid = match self.new_order(
            uid,
            p,
            pe,
            deal,
            "stars",
            &t.to_string(),
            "waiting",
            "",
            &Proof::default(),
        ) {
            Ok(oid) => oid,
            Err(why) => return self.edit(chat, mid, &why, home).await,
        };
        let nonce = crate::util::rand_token(10);
        if let Err(e) = self.order_ref(oid, &format!("{} {}", nonce, n)) {
            self.order_failed(oid, &e);
            return self
                .edit(
                    chat,
                    mid,
                    "⚠️ <b>سفارش ثبت نشد</b>\n\n▫️ چند لحظه بعد دوباره امتحان کنید.",
                    home,
                )
                .await;
        }
        // 3.73: no dollar rate or formula for the customer; the amount alone on its line
        self.edit(
            chat,
            mid,
            &page(
                "⭐️ پرداخت با استارز",
                &[
                    &[
                        fact("سفارش", &ltr(&format!("#{}", oid))),
                        fact("مبلغ", &ltr(&format!("{} ⭐️", n))),
                        fact("معادل", &toman(t)),
                    ]
                    .join("\n"),
                    "👇 در پیام زیر، دکمه‌ی پرداخت را بزنید.",
                ],
            ),
            home,
        )
        .await;
        let title: String = format!("{} · #{}", brand_raw(self.db()), oid);
        let res = self.call_res("sendInvoice", json!({
            "chat_id": chat, "title": title, "description": format!("{} · {}", p.name, crate::shop::service_name(&p.service)).chars().take(250).collect::<String>(),
            "payload": format!("kk:{}:{}", oid, nonce), "currency": "XTR", "prices": [{"label": p.name.chars().take(30).collect::<String>(), "amount": n}],
        })).await;
        if let Err(e) = res {
            self.order_failed(oid, &e);
            self.send(
                chat,
                &format!(
                    "⚠️ <b>فاکتور استارز ساخته نشد</b>\n\n▫️ {}\n▫️ روش دیگری انتخاب کنید.",
                    esc(&e)
                ),
                None,
            )
            .await;
        }
    }

    /// The Stars order a payment is for: its payload, its customer, its currency and its exact amount, still waiting
    fn stars_order(&self, uid: i64, payload: &str, currency: &str, total: i64) -> Option<i64> {
        let mut it = payload.strip_prefix("kk:")?.splitn(2, ':');
        let oid: i64 = it.next()?.parse().ok()?;
        let nonce = it.next()?;
        let (tg, method, status, rf, created): (i64, String, String, String, i64) =
            self.db().with(|c| {
                c.query_row(
                    "SELECT tg_id,method,status,ref,COALESCE(created,0) FROM orders WHERE id=?1",
                    [oid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .ok()
            })?;
        let mut w = rf.split_whitespace();
        let ok = tg == uid
            && method == "stars"
            && status == "waiting"
            && currency == "XTR"
            && w.next() == Some(nonce)
            && w.next().and_then(|x| x.parse::<i64>().ok()) == Some(total)
            && now() - created < 86400;
        ok.then_some(oid)
    }

    /// Telegram asks before taking the Stars: yes only for a real, waiting order of this customer at its price
    async fn on_pre_checkout(&self, q: &Value) {
        let uid = q["from"]["id"].as_i64().unwrap_or(0);
        let ok = self
            .stars_order(
                uid,
                q["invoice_payload"].as_str().unwrap_or(""),
                q["currency"].as_str().unwrap_or(""),
                q["total_amount"].as_i64().unwrap_or(-1),
            )
            .is_some();
        let mut body = json!({"pre_checkout_query_id": q["id"], "ok": ok});
        if !ok {
            body["error_message"] = json!("این فاکتور دیگر معتبر نیست. دوباره خرید کنید.");
        }
        self.best_effort("answerPreCheckoutQuery", body).await;
    }

    /// The Stars were really paid (Telegram's own message): the order is delivered once; a payment that fits
    /// no waiting order is given back
    async fn on_stars_paid(&self, m: &Value) {
        let sp = &m["successful_payment"];
        let uid = m["from"]["id"].as_i64().unwrap_or(0);
        let charge = sp["telegram_payment_charge_id"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let total = sp["total_amount"].as_i64().unwrap_or(0);
        let currency = sp["currency"].as_str().unwrap_or("");
        if charge.is_empty() || currency != "XTR" || self.tx_used(&charge) {
            return;
        }
        match self.stars_order(
            uid,
            sp["invoice_payload"].as_str().unwrap_or(""),
            currency,
            total,
        ) {
            Some(oid) => {
                let rf: String = self.db().with(|c| {
                    c.query_row("SELECT ref FROM orders WHERE id=?1", [oid], |r| r.get(0))
                        .unwrap_or_default()
                });
                let claimed = match self.claim_payment(
                    oid,
                    "paid",
                    &format!("{} {}", rf, charge),
                    "stars",
                    &charge,
                ) {
                    Ok(x) => x,
                    Err(e) => {
                        self.notify_admins(&format!("⚠️ پرداخت استارز سفارش #{} ثبت نشد: <code>{}</code>\nشناسه: <code>{}</code>", oid, esc(&e), esc(&charge)), None, None).await;
                        false
                    }
                };
                if claimed {
                    self.edit_ok(
                        uid,
                        0,
                        &format!(
                            "✅ <b>پرداخت شما رسید</b>\n\n▫️ مبلغ: <b>{} استارز</b>\n▫️ سفارش: <b>#{}</b>\n\n⏳ اشتراک در حال ساخت است…",
                            total, oid
                        ),
                        None,
                    )
                    .await;
                    self.fulfill(oid).await;
                }
            }
            None => {
                let back = self
                    .call_res(
                        "refundStarPayment",
                        json!({"user_id": uid, "telegram_payment_charge_id": charge}),
                    )
                    .await
                    .is_ok();
                self.send(uid, if back { "↩️ <b>استارزهای شما برگشت</b>\n\n▫️ آن فاکتور دیگر باز نبود.\n▫️ دوباره خرید کنید." } else { "⚠️ <b>آن فاکتور دیگر باز نبود</b>\n\n▫️ پشتیبانی پرداخت شما را پیگیری می‌کند." }, None).await;
                self.notify_admins(&format!("⚠️ پرداخت {} استارز از <code>{}</code> به سفارش فعالی نخورد{}.\nشناسه: <code>{}</code>", total, uid, if back { " و برگردانده شد" } else { " و برگرداندن نشد" }, esc(&charge)), None, None).await;
            }
        }
    }

    /// (id, tg_id, plan_id, kind, target, method, status, amount, ref, discount)
    #[allow(clippy::type_complexity)]
    fn order(
        &self,
        oid: i64,
    ) -> Option<(
        i64,
        i64,
        i64,
        String,
        i64,
        String,
        String,
        String,
        String,
        String,
    )> {
        self.db().with(|c| c.query_row(
            "SELECT id,tg_id,plan_id,kind,target,method,status,amount,ref,discount FROM orders WHERE id=?1", [oid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?)),
        ).ok())
    }

    /// What the payment gateway says about a waiting gateway order (NOWPayments `np`, ZarinPal `zp`)
    async fn gateway_state(&self, oid: i64) -> GwState {
        let Some(o) = self.order(oid) else {
            return GwState::Error("no such order".into());
        };
        if o.5 == "np" {
            let r = self
                .http
                .get(format!("https://api.nowpayments.io/v1/payment/{}", o.8))
                .header("x-api-key", self.db().get("np_key"))
                .timeout(std::time::Duration::from_secs(15))
                .send()
                .await;
            let v = match r {
                // an error page or a refused key is never read as a state
                Ok(r) if !r.status().is_success() => {
                    return GwState::Error(format!("NOWPayments: HTTP {}", r.status()))
                }
                Ok(r) => match r.json::<Value>().await {
                    Ok(v) => v,
                    Err(e) => return GwState::Error(format!("NOWPayments answer: {}", e)),
                },
                Err(e) => return GwState::Error(format!("NOWPayments: {}", e)),
            };
            return np_state(&v, oid, &o.8);
        }
        if o.5 == "zp" {
            let amount: i64 = o.7.parse().unwrap_or(0);
            let r = self.http.post("https://payment.zarinpal.com/pg/v4/payment/verify.json").json(&json!({
                "merchant_id": self.db().get("zp_merchant"), "amount": amount * 10, "authority": o.8
            })).timeout(std::time::Duration::from_secs(15)).send().await;
            let v = match r {
                // an error page or a refused key is never read as a state
                Ok(r) if !r.status().is_success() => {
                    return GwState::Error(format!("ZarinPal: HTTP {}", r.status()))
                }
                Ok(r) => match r.json::<Value>().await {
                    Ok(v) => v,
                    Err(e) => return GwState::Error(format!("ZarinPal answer: {}", e)),
                },
                Err(e) => return GwState::Error(format!("ZarinPal: {}", e)),
            };
            return zp_state(&v);
        }
        GwState::Error("not a gateway order".into())
    }

    /// Settles a waiting gateway order by what the gateway says: paid → recorded (its payment id once, for good)
    /// and delivered; partly paid / failed / expired → the order is closed as that and the customer (and, for a
    /// partial payment, the admins) told; still waiting or a failed check → nothing changes. True = delivered.
    async fn settle_gateway(&self, oid: i64) -> bool {
        let Some(o) = self.order(oid) else {
            return false;
        };
        if o.6 != "waiting" {
            return false;
        }
        match self.gateway_state(oid).await {
            GwState::Paid(id) => {
                let rf = format!("{} {}", o.8, id);
                match self.claim_payment(oid, "paid", &rf, &o.5, &format!("{}:{}", o.5, id)) {
                    Ok(true) => {
                        self.fulfill(oid).await;
                        true
                    }
                    Ok(false) => false,
                    Err(e) => {
                        self.notify_admins(
                            &format!(
                                "⚠️ پرداخت درگاه سفارش #{} ثبت نشد: <code>{}</code>",
                                oid,
                                esc(&e)
                            ),
                            None,
                            None,
                        )
                        .await;
                        false
                    }
                }
            }
            GwState::Partial(what) => {
                if self
                    .db()
                    .exec(
                        "UPDATE orders SET status='partial' WHERE id=?1 AND status='waiting'",
                        &[&oid],
                    )
                    .unwrap_or(0)
                    == 1
                {
                    self.send(o.1, &format!("⚠️ <b>پرداخت کامل نشد</b>\n\n▫️ سفارش: <b>#{}</b>\n▫️ رسیده: <b>{}</b>\n▫️ پشتیبانی: {}\n\n👇 برای تکمیل یا بازگشت وجه پیام دهید.", oid, esc(&what), esc(&self.db().get("support"))), None).await;
                    self.notify_admins(
                        &format!(
                            "⚠️ سفارش #{} ناقص پرداخت شد ({}).\nمشتری: <code>{}</code>",
                            oid,
                            esc(&what),
                            o.1
                        ),
                        None,
                        None,
                    )
                    .await;
                }
                false
            }
            GwState::Failed(why) => {
                if self
                    .db()
                    .exec(
                        "UPDATE orders SET status='failed' WHERE id=?1 AND status='waiting'",
                        &[&oid],
                    )
                    .unwrap_or(0)
                    == 1
                {
                    self.send(o.1, &format!("❌ <b>پرداخت انجام نشد</b>\n\n▫️ سفارش: <b>#{}</b>\n▫️ دلیل: <b>{}</b>\n\n👇 می‌توانید دوباره خرید کنید.", oid, esc(&why)), None).await;
                }
                false
            }
            GwState::Waiting | GwState::Error(_) => false,
        }
    }

    /// Delivers a paid / approved order exactly once. Everything the order changes in the database happens in ONE
    /// `BEGIN IMMEDIATE` transaction: the order flips to `done`, the account is made / renewed / upgraded, the
    /// discount code loses one use, the gifts kept in the bank and the inviter's reward are applied. Any failure
    /// rolls all of it back (the order is then marked `error` for the admins, nothing half done stays). A
    /// rejected or failed order is never delivered.
    async fn fulfill(&self, oid: i64) {
        let Some(o) = self.order(oid) else { return };
        if matches!(o.6.as_str(), "done" | "rejected" | "failed") {
            return;
        }
        // the plan was deleted after the order was placed: the paid order stays (as an error, in the admin's
        // open orders) and both sides are told, instead of being closed with nothing delivered
        let Some(p) = self.plan(o.2) else {
            let marked = self.db().exec("UPDATE orders SET status='error' WHERE id=?1 AND status NOT IN ('done','error','rejected','failed')", &[&oid]).unwrap_or(0);
            if marked == 1 {
                self.notify_admins(&format!("⚠️ سفارش #{} پرداخت شده ولی پلن آن (#{}) حذف شده و اشتراکی ساخته نشد.\nمشتری: <code>{}</code>\nلطفاً اشتراک را دستی بسازید یا تمدید کنید.", oid, o.2, o.1), None, None).await;
            }
            self.send(o.1, &format!("✅ <b>پرداخت شما ثبت شد</b>\n\n▫️ سفارش: <b>#{}</b>\n\n⏳ پشتیبانی اشتراک شما را دستی می‌سازد.", oid), None).await;
            return;
        };
        // everything read from settings before the database is locked
        let ctx = Deliver {
            oid,
            tg: o.1,
            kind: o.3.clone(),
            target: o.4,
            discount: o.9.clone(),
            personal: !o.9.is_empty() && self.is_personal(&o.9),
            back: !o.9.is_empty() && o.9 == self.back_code(),
            name: match self.cfg_name_for(o.1) {
                Some(n) => format!("pick:{}", n),
                None => "auto".to_string(),
            },
            nodes: self.pick_nodes(p.countries),
            protocols: self.db().service_protocols(&p.service),
            vip_protocols: self.db().service_protocols("vip"),
            bonus_pct: self.num_set("renew_bonus_pct", 0, 100) as f64,
            refs: RefCfg::read(self.db()),
        };
        let res = self.db().immediate(|c| deliver_tx(c, &ctx, &p));
        let out = match res {
            Ok(Some(out)) => out,
            // another call delivered it (or it was rejected) meanwhile
            Ok(None) => return,
            Err(e) => {
                self.note_write("a failed delivery not marked", "UPDATE orders SET status='error' WHERE id=?1 AND status NOT IN ('done','rejected','failed')", &[&oid]);
                self.notify_admins(
                    &format!("⚠️ خطا در سفارش #{}: <code>{}</code>", oid, esc(&e)),
                    None,
                    None,
                )
                .await;
                self.send(
                    o.1,
                    "✅ <b>پرداخت شما ثبت شد</b>\n\n⏳ ساخت اشتراک کمی طول می‌کشد؛ پشتیبانی پیگیر است.",
                    None,
                )
                .await;
                return;
            }
        };
        let u = out.user;
        let renewed = o.3 == "renew" && o.4 > 0;
        let mut head = if o.3 == "upgrade" {
            if crate::upgrade::fresh(&p.category) {
                "✅ <b>ارتقای شما انجام شد</b>".to_string()
            } else {
                "✅ <b>ارتقای شما انجام شد</b>\n▫️ لینک، حجم و تاریخ همان است".to_string()
            }
        } else if renewed {
            self.tx("txt_renewed")
        } else {
            self.tx("txt_bought")
        };
        if out.bonus_gb > 0.0 {
            head.push_str(&format!(
                "\n🎁 هدیه‌ی تمدید به‌موقع: <b>{}</b>",
                gb_fa(out.bonus_gb)
            ));
        }
        if let Some((title, gb, days)) = &out.campaign {
            head.push_str(&format!(
                "\n🎉 {}: <b>{}</b>",
                esc(title),
                gift_text(*days, *gb)
            ));
        }
        let (t, kb) = self.delivery(&head, &u, &p.name);
        // 3.84: a purchase from the Kanki app: the app sees this account by itself (it reads the handover's status)
        let from_app: bool = self.db().with(|c| {
            c.query_row(
                "SELECT COALESCE(src,'')='app' FROM orders WHERE id=?1",
                [oid],
                |r| r.get(0),
            )
            .unwrap_or(false)
        });
        if from_app {
            crate::appapi::intent_delivered(&self.app, oid, u.id);
        }
        // the payment page is done with: the chat ends on what was bought
        self.close_screen(o.1).await;
        self.send(o.1, &t, Some(kb)).await;
        if !out.code_ok {
            self.notify_admins(&format!("⚠️ سفارش #{} با کد تخفیف <code>{}</code> پرداخت و تحویل شد، ولی این کد موقع تحویل دیگر معتبر نبود (تمام، حذف یا منقضی شده).", oid, esc(&o.9)), None, None).await;
        }
        if let Some((gb, days)) = out.bank {
            self.send(
                o.1,
                &page(
                    "🎁 پاداش دعوت‌ها اضافه شد",
                    &[&[
                        fact("مقدار", &gift_text(days, gb)),
                        fact("به اشتراک", &esc(&u.username)),
                    ]
                    .join("\n")],
                ),
                None,
            )
            .await;
        }
        if let Some(r) = out.referral {
            self.tell_referrer(&r).await;
        }
        self.set_menu(o.1).await;
        let a = self.app.clone();
        tokio::spawn(async move { sync::sync_all(&a).await });
    }

    /// The tier and protocols of an account a plan of `service` was delivered to (see `service_tx`)
    #[cfg(test)]
    fn set_service(&self, id: i64, service: &str, upgrade: bool) -> Result<(), String> {
        let add = self.db().service_protocols(service);
        self.db()
            .immediate(|c| service_tx(c, id, service, &add, upgrade))
    }

    /// A friend from someone's invite link bought (`gb` of the plan): the inviter's reward, in one transaction
    #[cfg(test)]
    async fn reward_referrer(&self, tg: i64, gb: f64) {
        let cfg = RefCfg::read(self.db());
        match self.db().immediate(|c| referral_tx(c, tg, gb, &cfg)) {
            Ok(Some(r)) => {
                self.tell_referrer(&r).await;
                let a = self.app.clone();
                tokio::spawn(async move { sync::sync_all(&a).await });
            }
            Ok(None) => {}
            Err(e) => {
                self.notify_admins(
                    &format!(
                        "⚠️ هدیه‌ی دعوت برای خرید <code>{}</code> ثبت نشد: <code>{}</code>",
                        tg,
                        esc(&e)
                    ),
                    None,
                    None,
                )
                .await
            }
        }
    }

    /// Tells an inviter what their friend's purchase gave them
    async fn tell_referrer(&self, r: &RefOut) {
        let what = gift_text(r.days, r.gb);
        let title = if r.first {
            "🎉 دوست شما اولین خرید را انجام داد"
        } else {
            "🎉 دوست شما دوباره خرید کرد"
        };
        let (facts, go) = match &r.account {
            Some(name) => (
                [fact("پاداش", &what), fact("به اشتراک", &esc(name))].join("\n"),
                "ref",
            ),
            None => (
                [
                    fact("پاداش", &what),
                    "▫️ با خرید یا تمدید بعدی به اشتراک شما اضافه می‌شود".to_string(),
                ]
                .join("\n"),
                "buy",
            ),
        };
        self.send(
            r.by,
            &page(title, &[&facts]),
            Some(ik(vec![vec![b(&self.bt(go), go)]])),
        )
        .await;
    }

    /// A new customer from a friend's link: the first-purchase discount, and the friend hears of it
    async fn welcome_friend(&self, uid: i64, by: i64, name: &str) {
        let pct: i64 = self.db().get("ref_new_pct").parse().unwrap_or(0);
        if self.give_offer(uid, pct, 7 * 86400) {
            self.send(
                uid,
                &page(
                    "🎁 هدیه‌ی خوش‌آمد",
                    &[&[
                        fact("تخفیف خرید اول", &pct_fa(pct)),
                        fact("اعتبار", "7 روز"),
                    ]
                    .join("\n")],
                ),
                Some(ik(vec![vec![b(&self.bt("buy"), "buy")]])),
            )
            .await;
        }
        let n = if name.trim().is_empty() {
            "یک نفر".to_string()
        } else {
            esc(name.trim())
        };
        self.send(
            by,
            &page(
                "👋 یک دوست با لینک شما آمد",
                &[&[
                    fact("نام", &n),
                    "▫️ با هر خرید او، پاداش شما اضافه می‌شود".to_string(),
                ]
                .join("\n")],
            ),
            None,
        )
        .await;
    }

    /// The invite page: what both sides get, the link with a share button, and how it went so far
    async fn ref_page(&self, uid: i64) -> (String, Value) {
        let me = self.my_username().await;
        let db = self.db();
        let (invited, buyers, earned, bank): (i64, i64, f64, f64) = db.with(|c| {
            let invited = c.query_row("SELECT COUNT(*) FROM bot_users WHERE ref_by=?1", [uid], |r| r.get(0)).unwrap_or(0);
            let buyers = c.query_row("SELECT COUNT(*) FROM bot_users WHERE ref_by=?1 AND ref_rewarded=1", [uid], |r| r.get(0)).unwrap_or(0);
            let (e, k) = c.query_row("SELECT COALESCE(ref_earned_gb,0), COALESCE(ref_bank_gb,0) FROM bot_users WHERE tg_id=?1", [uid], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((0.0, 0.0));
            (invited, buyers, e, k)
        });
        let (pct, newp) = (
            db.get("ref_pct"),
            db.get("ref_new_pct").parse::<i64>().unwrap_or(0),
        );
        let (gb, days) = (
            db.get("ref_gb").parse::<f64>().unwrap_or(0.0),
            db.get("ref_days").parse::<i64>().unwrap_or(0),
        );
        let mut gives: Vec<String> = vec![];
        if newp > 0 {
            gives.push(format!(
                "🎁 دوست شما: <b>{} تخفیف</b> خرید اول",
                pct_fa(newp)
            ));
        }
        if gb > 0.0 || days > 0 {
            gives.push(format!(
                "🥇 شما، با اولین خرید او: <b>{}</b>",
                gift_text(days, gb)
            ));
        }
        let pf = pct.trim().parse::<f64>().unwrap_or(0.0);
        if pf > 0.0 {
            gives.push(format!(
                "♾ شما، با هر خرید او: <b>{} حجم</b> همان خرید",
                ltr(&format!("{}%", pf))
            ));
        }
        let mut now_ = vec![
            fact("دعوت‌شده", &invited.to_string()),
            fact("خریدار", &buyers.to_string()),
            fact("پاداش گرفته‌شده", &gb_fa((earned * 10.0).round() / 10.0)),
        ];
        if bank > 0.0 {
            now_.push(fact(
                "ذخیره برای خرید بعدی",
                &gb_fa((bank * 10.0).round() / 10.0),
            ));
        }
        let mut t = page("🤝 دعوت دوستان", &[&gives.join("\n"), &now_.join("\n")]);
        let mut rows: Kb = vec![];
        if me.is_empty() {
            // Telegram did not say the bot's name yet and none is saved: no broken link, a retry instead
            t.push_str("\n\n⚠️ لینک دعوت چند لحظه‌ی دیگر آماده می‌شود.");
        } else {
            let link = format!("https://t.me/{}?start=ref_{}", me, uid);
            t.push_str(&format!(
                "\n\n🔗 <b>لینک شما</b>\n{}",
                ltr(&format!("<code>{}</code>", esc(&link)))
            ));
            let share = format!(
                "https://t.me/share/url?url={}&text={}",
                url_enc(&link),
                url_enc(&if newp > 0 {
                    format!(
                        "با این لینک عضو {} شوید و {}% تخفیف خرید اول بگیرید 🎁",
                        brand_raw(db),
                        newp
                    )
                } else {
                    format!("{}؛ دسترسی ساده و امن 🚀", brand_raw(db))
                })
            );
            rows.push(vec![b("📋 کپی لینک دعوت", &format!("copy:{}", link))]);
            rows.push(vec![b("📤 ارسال برای دوستان", &format!("url:{}", share))]);
        }
        rows.push(vec![b(&self.bt("back"), "home")]);
        (t, ik(rows))
    }

    /// Receipts of `uid` an admin rejected in the last 24 hours (a read error counts as the limit)
    fn rejected_recently(&self, uid: i64) -> i64 {
        self.db().with(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM orders WHERE tg_id=?1 AND status='rejected' AND decided>?2",
                rusqlite::params![uid, now() - 86400],
                |r| r.get(0),
            )
            .unwrap_or(REJECT_LIMIT)
        })
    }

    /// An admin's decision on a pending (or failed-delivery) order, in one transaction: `to` is approved or rejected.
    /// An approved TON order the chain did not match by itself takes its transaction now (`pay_tx`): one another
    /// order already took is refused (Err "payment already used"). Ok(false) when someone decided first.
    fn decide(&self, oid: i64, to: &str) -> Result<bool, String> {
        self.db().immediate(|c| {
            let n = c.execute("UPDATE orders SET status=?1, decided=?3 WHERE id=?2 AND status IN ('pending','error')", rusqlite::params![to, oid, now()]).map_err(sqlerr)?;
            if n != 1 {
                return Ok(false);
            }
            let (method, rf): (String, String) = c.query_row("SELECT method, COALESCE(ref,'') FROM orders WHERE id=?1", [oid], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sqlerr)?;
            if to != "approved" || method != "ton" {
                return Ok(true);
            }
            // «memo nano hash»: an order paid by the chain alone has its hash already taken for itself
            let Some(h) = rf.split_whitespace().nth(2) else { return Ok(true) };
            let (key, old) = crate::pay::tx_forms(h);
            let owner: Option<i64> = rusqlite::OptionalExtension::optional(
                c.query_row("SELECT oid FROM pay_tx WHERE id IN (?1,?2) LIMIT 1", [&key, &old], |r| r.get(0))).map_err(sqlerr)?;
            match owner {
                Some(x) if x == oid => Ok(true),
                Some(_) => Err("payment already used".into()),
                None if crate::db::txn::use_payment(c, &key, "ton", oid)? => Ok(true),
                None => Err("payment already used".into()),
            }
        })
    }

    async fn review(&self, _chat: i64, _mid: i64, q: &Value, approve: bool, oid: i64) {
        let qid = q["id"].as_str().unwrap_or("").to_string();
        let Some(o) = self.order(oid) else {
            return self
                .answer(
                    &qid,
                    "این سفارش دیگر وجود ندارد (مثلاً حسابِ آن حذف شده).",
                    true,
                )
                .await;
        };
        // approve and reject tapped together (or twice): only the first decision counts
        let to = if approve { "approved" } else { "rejected" };
        match self.decide(oid, to) {
            Ok(true) => {}
            Ok(false) => return self.answer(&qid, "این سفارش قبلاً بررسی شده.", true).await,
            Err(e) if e == "payment already used" => {
                return self
                    .answer(
                        &qid,
                        "⚠️ این تراکنش TON قبلاً برای سفارش دیگری پذیرفته شده؛ تأیید نشد.",
                        true,
                    )
                    .await
            }
            Err(e) => {
                return self
                    .answer(&qid, &format!("⚠️ ثبت تصمیم نشد: {}", e), true)
                    .await
            }
        }
        // the button stops loading at once: making the account and sending it can take a few seconds
        self.answer(
            &qid,
            if approve {
                "✅ سفارش تأیید شد؛ کانفیگ برای مشتری ارسال می‌شود"
            } else {
                "❌ سفارش رد شد"
            },
            false,
        )
        .await;
        let (date, time) = crate::channel::fa_datetime(now());
        let (date, time) = (fa_num(&date), fa_num(&time));
        if approve {
            self.mark_order(oid, q, "⏳ تأیید شد؛ در حال ساخت و ارسال کانفیگ…")
                .await;
            self.fulfill(oid).await;
            let done = self.order(oid).map(|o| o.6 == "done").unwrap_or(false);
            let note = if done {
                format!(
                    "✅ این سفارش در تاریخ {} و ساعت {} تأیید و تحویل شد",
                    date, time
                )
            } else {
                format!("⚠️ این سفارش در تاریخ {} و ساعت {} تأیید شد ولی تحویل نشد (خطا جدا فرستاده شد)", date, time)
            };
            self.mark_order(oid, q, &note).await;
        } else {
            self.mark_order(
                oid,
                q,
                &format!("❌ این سفارش در تاریخ {} و ساعت {} رد شد", date, time),
            )
            .await;
            let left = REJECT_LIMIT - self.rejected_recently(o.1);
            let warn = if left <= 0 {
                "\n▫️ تا 24 ساعت رسید تازه پذیرفته نمی‌شود.".to_string()
            } else {
                String::new()
            };
            self.send(
                o.1,
                &format!(
                    "❌ <b>رسید شما تأیید نشد</b>\n\n▫️ سفارش: <b>#{}</b>\n▫️ پشتیبانی: {}{}",
                    oid,
                    esc(&self.db().get("support")),
                    warn
                ),
                None,
            )
            .await;
        }
        self.order_msgs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&oid);
    }

    /// A giveaway prize: only for the Telegram account in the claim, only once (the claims row is taken before
    /// anything is created, so a double tap or a forwarded link can't make a second account).
    async fn claim_prize(&self, uid: i64, chat: i64, p: &str) {
        let home = Some(ik(vec![vec![b(&self.bt("home"), "home")]]));
        let c = match parse_claim(p, &giveaway_secret(&self.app)) {
            Ok(c) => c,
            Err(e) => {
                let t = if e == "off" {
                    "⏳ <b>تحویل جایزه‌ها هنوز شروع نشده</b>\n\n▫️ کمی بعد دوباره امتحان کنید."
                } else {
                    "⛔️ <b>این لینک جایزه معتبر نیست</b>"
                };
                self.send(chat, t, home).await;
                return;
            }
        };
        if c.tg != uid {
            self.send(
                chat,
                "⛔️ <b>این جایزه برای حساب دیگری است</b>\n\n▫️ فقط برنده می‌تواند آن را بگیرد.",
                home,
            )
            .await;
            return;
        }
        let key = format!("{}:{}:{}", c.tag, c.gid, c.n);
        // ElClasicoP (the prediction) / ElClasicoW1 … (the draw); a number is added when the name is taken
        let base: String = c.tag.chars().take(9).collect();
        let base = if c.n == 0 {
            format!("{}P", base)
        } else {
            format!("{}W{}", base, c.n)
        };
        let notes = format!("giveaway {}", key);
        let protos = self.db().service_protocols("vip");
        let nodes = self.pick_nodes(0);
        // the claim row and the account in ONE transaction: a double tap or a forwarded link gets one account,
        // and a failed account leaves the prize unclaimed
        let made = self.db().immediate(|cx| {
            if cx.execute("INSERT OR IGNORE INTO claims(id, tg_id, user_id, created) VALUES(?1, ?2, 0, ?3)", rusqlite::params![key, uid, now()]).map_err(sqlerr)? != 1 {
                return Ok(None);
            }
            let u = crate::db::txn::create_user(cx, &format!("pick:{}", base), c.gb as f64, c.days, 1, &protos, &nodes, &notes, uid)?;
            // a prize is a VIP account: the tier is set, never read from its cores (VIP and an old PRO share them)
            cx.execute("UPDATE users SET tier='vip' WHERE id=?1", [u.id]).map_err(sqlerr)?;
            cx.execute("UPDATE claims SET user_id=?1 WHERE id=?2", rusqlite::params![u.id, key]).map_err(sqlerr)?;
            Ok(Some(u))
        });
        let made = match made {
            Ok(None) => {
                self.send(
                    chat,
                    "✅ <b>این جایزه را قبلاً گرفته‌اید</b>\n\n▫️ در «سرویس‌های من» آن را ببینید.",
                    home,
                )
                .await;
                return;
            }
            Ok(Some(u)) => Ok(u),
            Err(e) => Err(e),
        };
        match made {
            Ok(u) => {
                let a = self.app.clone();
                tokio::spawn(async move { sync::sync_all(&a).await });
                let head = format!(
                    "🎁 <b>جایزه‌ی شما آماده است</b>\n\n▫️ حجم: <b>{} گیگ</b>\n▫️ اعتبار: <b>{} روز</b>",
                    c.gb, c.days
                );
                self.send(
                    chat,
                    &format!("{}\n\n{}", head, self.account_msg(&u)),
                    Some(self.acct_kb(&u, vec![vec![b(&self.bt("home"), "home")]])),
                )
                .await;
                self.notify_admins(&format!("🎁 جایزه‌ی قرعه‌کشی تحویل شد: <b>{}</b> ({} گیگ، {} روز) · {} · <code>{}</code>", esc(&u.username), c.gb, c.days, esc(&key), uid), None, None).await;
            }
            Err(e) => {
                // rolled back: nothing was created, the claim can be tried again
                self.notify_admins(
                    &format!(
                        "⚠️ خطای ساخت جایزه‌ی قرعه‌کشی {}: <code>{}</code>",
                        esc(&key),
                        esc(&e)
                    ),
                    None,
                    None,
                )
                .await;
                self.send(
                    chat,
                    "⚠️ <b>جایزه ساخته نشد</b>\n\n▫️ کمی بعد دوباره امتحان کنید.",
                    home,
                )
                .await;
            }
        }
    }

    /// One free trial per Telegram user, for everyone (admins too): a flag in bot_users, or an existing trial account.
    /// The flag stays after the finished trial is deleted, so it cannot be taken again.
    fn trial_taken(&self, uid: i64) -> bool {
        let used: i64 = self.db().with(|c| {
            c.query_row(
                "SELECT trial_used FROM bot_users WHERE tg_id=?1",
                [uid],
                |r| r.get(0),
            )
            .unwrap_or(0)
        });
        used == 1
            || self
                .db()
                .users_of_tg(uid)
                .iter()
                .any(|u| u.notes == "trial")
    }

    async fn trial(&self, uid: i64, chat: i64, mid: i64) {
        self.trial_ok(uid, chat, mid).await;
    }

    /// The free trial; true when the customer got the new account in the chat
    async fn trial_ok(&self, uid: i64, chat: i64, mid: i64) -> bool {
        let back = Some(ik(vec![
            vec![b(&self.bt("buy"), "buy")],
            vec![b(&self.bt("back"), "home")],
        ]));
        if !self.db().on("trial_on") {
            self.edit(chat, mid, "🎁 <b>تست رایگان</b>\n\n▫️ الان فعال نیست.", back)
                .await;
            return false;
        }
        let again = "🎁 <b>تست رایگان</b>\n\n▫️ شما قبلاً تست خود را گرفته‌اید.";
        if self.trial_taken(uid) {
            self.edit(chat, mid, again, back).await;
            return false;
        }
        // small and short (300 MB for 3 hours): enough to see the speed and the ping, not enough to live on;
        // one user, and one trial per Telegram account
        let mb = self.num_set("trial_mb", 10, 10240);
        let hours = self.num_set("trial_hours", 1, 720);
        let name = match self.cfg_name_for(uid) {
            Some(n) => format!("pick:{}", n),
            None => "auto-test".to_string(),
        };
        // 3.82: the bot's trial is both services it sells in one account (V2Ray + AmneziaWG / WireGuard), 500 MB for
        // 2 hours by default: enough to try both and see which suits, too little to live on with several accounts.
        // The VIP trial is taken inside the Kanki app.
        let protos = format!(
            "{},{}",
            self.db().service_protocols("basic"),
            self.db().service_protocols("pro")
        );
        // the claim and the account in ONE transaction: a double tap (or the bot and the mini app at once) gets
        // one trial, and a failed account leaves the trial unclaimed
        let made = self.db().immediate(|c| {
            c.execute(
                "INSERT OR IGNORE INTO bot_users(tg_id,joined) VALUES(?1,?2)",
                rusqlite::params![uid, now()],
            )
            .map_err(sqlerr)?;
            if c.execute(
                "UPDATE bot_users SET trial_used=1 WHERE tg_id=?1 AND COALESCE(trial_used,0)=0",
                [uid],
            )
            .map_err(sqlerr)?
                != 1
            {
                return Ok(None);
            }
            if users_of_tg_tx(c, uid)?.iter().any(|u| u.notes == "trial") {
                return Ok(None);
            }
            let u = crate::db::txn::create_user(
                c,
                &name,
                mb as f64 / 1024.0,
                1,
                1,
                &protos,
                "",
                "trial",
                uid,
            )?;
            c.execute(
                "UPDATE users SET expires_at=?1 WHERE id=?2",
                rusqlite::params![now() + hours * 3600, u.id],
            )
            .map_err(sqlerr)?;
            crate::db::txn::user(c, u.id)
                .map(Some)
                .ok_or_else(|| "not found".to_string())
        });
        let made = match made {
            Ok(Some(u)) => Ok(u),
            Ok(None) => {
                self.edit(chat, mid, again, back).await;
                return false;
            }
            Err(e) => Err(e),
        };
        match made {
            Ok(u) => {
                let a = self.app.clone();
                tokio::spawn(async move { sync::sync_all(&a).await });
                let (t, kb) = self.trial_delivery(&u, mb, hours);
                if self.edit_ok(chat, mid, &t, Some(kb)).await {
                    self.set_menu(uid).await;
                    return true;
                }
                // the customer never got it (the bot cannot message them): the account goes and the trial stays theirs
                if let Err(e) = crate::api::delete_user(&self.app, u.id) {
                    eprintln!("bot: the undelivered trial {} was not removed: {}", u.id, e);
                    return false;
                }
                if let Err(e) = self
                    .db()
                    .exec("UPDATE bot_users SET trial_used=0 WHERE tg_id=?1", &[&uid])
                {
                    eprintln!("bot: the trial of {} is still marked used: {}", uid, e);
                }
                let a = self.app.clone();
                tokio::spawn(async move { sync::sync_all(&a).await });
                false
            }
            Err(e) => {
                // rolled back: nothing was created and the trial is still theirs
                self.notify_admins(
                    &format!("⚠️ خطای ساخت تست: <code>{}</code>", esc(&e)),
                    None,
                    None,
                )
                .await;
                self.edit(
                    chat,
                    mid,
                    "⚠️ <b>تست ساخته نشد</b>\n\n▫️ چند دقیقه بعد دوباره امتحان کنید.",
                    back,
                )
                .await;
                false
            }
        }
    }

    // ============================================================ مدیریت
    /// The admin menu: four groups, each opens its own page (`admin_group`)
    fn adm_kb(&self) -> Value {
        let open: i64 = self.db().with(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM orders WHERE status IN ('pending','error')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0)
        });
        let orders = if open > 0 {
            format!("📦 سفارش‌ها و مالی · {} باز", open)
        } else {
            "📦 سفارش‌ها و مالی".to_string()
        };
        let mini = crate::miniapp::url(&self.app);
        let mut rows: Kb = vec![
            vec![b("🎉 هدیه و کمپین", &format!("@{}@a:camp", GREEN))],
            vec![b(&orders, "ag:o")],
            vec![b("👥 کاربران و اتصالات", "ag:u")],
            vec![b("⚙️ تنظیمات و تعرفه پلن‌ها", "ag:s")],
            vec![b("📢 پیام همگانی و ابزارها", "ag:t")],
            vec![b("⬅️ بازگشت", "home")],
        ];
        // the whole management in one place (3.48): the admin mini app
        if mini.starts_with("https://") {
            rows.insert(
                0,
                vec![b(
                    "⚙️ مدیریت ربات (فروش، پرداخت، پلن‌ها، کانال)",
                    &format!("webapp:miniapp:{}?admin=bot", mini),
                )],
            );
        }
        ik(rows)
    }

    /// One group of the admin menu: (title, buttons)
    fn admin_group(&self, g: &str) -> Option<(&'static str, Value)> {
        let back = vec![b("⬅️ پنل مدیریت", "adm")];
        let (t, rows): (&'static str, Kb) = match g {
            "o" => (
                "📦 <b>سفارش‌ها و مالی</b>",
                vec![
                    vec![
                        b("🧾 سفارش‌های باز", "a:pend"),
                        b("📈 آمار و فروش", "a:stats"),
                    ],
                    vec![b("💳 روش‌های پرداخت", "a:pay"), b("🎟 کدهای تخفیف", "a:disc")],
                    back,
                ],
            ),
            "u" => (
                "👥 <b>کاربران و اتصالات</b>",
                vec![
                    vec![
                        b("🔍 جستجوی کاربر", "a:search"),
                        b("➕ ساخت کانفیگ", "a:mk"),
                    ],
                    vec![b("🎉 هدیه و کمپین", "a:camp"), b("🎁 جبران قطعی", "a:gift")],
                    vec![b("🎁 تست رایگان", "a:trial")],
                    back,
                ],
            ),
            "s" => (
                "⚙️ <b>تنظیمات و تعرفه پلن‌ها</b>",
                vec![
                    vec![b("📦 پلن‌ها", "a:plans"), b("📂 دسته‌بندی‌ها", "a:cats")],
                    vec![b("🎨 دکمه‌ها و متن‌ها", "a:ui"), b("🎬 آموزش‌ها", "a:guides")],
                    vec![b("👥 دعوت و هدیه", "a:ref"), b("⚙️ تنظیمات عمومی", "a:gen")],
                    vec![b("📱 فایل‌های اپ (اندروید و ویندوز)", "a:apps")],
                    back,
                ],
            ),
            "t" => (
                "📢 <b>پیام همگانی و ابزارها</b>",
                vec![
                    vec![b("📣 پیام همگانی", "a:bc"), b("📌 سنجاق برای همه", "a:bcp")],
                    vec![b("📢 کانال هوشمند", "a:ch")],
                    back,
                ],
            ),
            _ => return None,
        };
        Some((t, ik(rows)))
    }

    fn onoff(&self, k: &str) -> &'static str {
        if self.db().on(k) {
            "🟢"
        } else {
            "⚪️"
        }
    }

    fn user_kb(&self, id: i64) -> Value {
        ik(vec![
            vec![
                b("➕ تمدید/افزایش", &format!("u:ext:{}", id)),
                b("🔄 ریست حجم", &format!("u:rst:{}", id)),
            ],
            vec![
                b("⏯ فعال/غیرفعال", &format!("u:tgl:{}", id)),
                b("🔑 لینک جدید", &format!("u:rgn:{}", id)),
            ],
            vec![
                b("🗑 حذف", &format!("u:del:{}", id)),
                b("🔗 جزئیات", &format!("u:inf:{}", id)),
            ],
            vec![b("🎁 هدیه حجم و زمان", &format!("u:gft:{}", id))],
            vec![b("⬅️ پنل مدیریت", "adm")],
        ])
    }

    /// صفحه‌های پنل مدیریت؛ اگر کلید شناخته شد true
    async fn admin_view(&self, uid: i64, chat: i64, mid: i64, d: &str) -> bool {
        let db = self.db();
        let back = Some(ik(vec![vec![b("⬅️ پنل مدیریت", "adm")]]));
        let set_wait = |w: Wait| {
            self.waits
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(uid, w);
        };
        match d {
            "adm" => {
                self.edit(
                    chat,
                    mid,
                    "👑 <b>پنل مدیریت</b>\n\n👇 یک بخش را انتخاب کنید:",
                    Some(self.adm_kb()),
                )
                .await;
                true
            }
            g if g.starts_with("ag:") => match self.admin_group(&g[3..]) {
                Some((t, kb)) => {
                    self.edit(chat, mid, t, Some(kb)).await;
                    true
                }
                None => false,
            },
            "a:stats" => {
                let us = db.users();
                let bu: i64 = db.with(|c| {
                    c.query_row("SELECT COUNT(*) FROM bot_users", [], |r| r.get(0))
                        .unwrap_or(0)
                });
                let r = revenue(db);
                let today: i64 = db.with(|c| {
                    c.query_row(
                        "SELECT COUNT(*) FROM orders WHERE status='done' AND created>?1",
                        [now() - 86400],
                        |r| r.get(0),
                    )
                    .unwrap_or(0)
                });
                let ns = db.nodes();
                let mut money = format!("💰 درآمد کل: <b>{}</b>", fa_toman(r.toman()));
                let lines: Vec<String> = [
                    ("💳 کارت / درگاه بانکی", r.card, String::new()),
                    (
                        "💎 TON",
                        r.ton,
                        if r.ton_nano > 0 {
                            format!(" (≈ {} TON)", crate::pay::ton_text(r.ton_nano))
                        } else {
                            String::new()
                        },
                    ),
                    (
                        "⭐️ استارز",
                        r.stars,
                        if r.star_count > 0 {
                            format!(" ({} ⭐️)", fa_num(&r.star_count.to_string()))
                        } else {
                            String::new()
                        },
                    ),
                ]
                .into_iter()
                .filter(|x| x.1 > 0)
                .map(|(n, t, x)| format!("   {}: {}{}", n, fa_toman(t), x))
                .collect();
                if !lines.is_empty() {
                    money.push_str(&format!("\n{}", lines.join("\n")));
                }
                if r.usd > 0.0 {
                    money.push_str(&format!(
                        "\n💵 درآمد دلاری (درگاه ارزی / کیف پول): <b>{:.2}$</b>",
                        r.usd
                    ));
                }
                let txt = format!(
                    "📈 <b>آمار</b>\n\n▫️ اشتراک‌ها: <b>{}</b>\n▫️ فعال: <b>{}</b>\n▫️ آنلاین: <b>{}</b>\n▫️ تمام‌شده: <b>{}</b>\n▫️ مصرف کل: <b>{:.1} گیگ</b>\n▫️ سرورها: <b>{}/{} آنلاین</b>\n\n▫️ کاربران ربات: <b>{}</b>\n▫️ فروش: <b>{}</b>\n▫️ فروش 24 ساعت اخیر: <b>{}</b>\n\n{}",
                    us.len(), us.iter().filter(|u| u.active()).count(), us.iter().filter(|u| u.online > 0).count(),
                    us.iter().filter(|u| !u.active()).count(), us.iter().map(|u| u.used_gb()).sum::<f64>(),
                    ns.iter().filter(|n| n.online).count(), ns.len(), bu, r.count, today, money);
                {
                    self.edit(chat, mid, &txt, back).await;
                    true
                }
            }
            "a:pend" => {
                let rows: Vec<(i64, String, String, String, i64)> = match db.rows(
                    "SELECT id,method,amount,status,tg_id FROM orders WHERE status IN ('pending','waiting','error') ORDER BY id DESC LIMIT 15", [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))) {
                    Ok(v) => v,
                    Err(e) => {
                        self.edit(chat, mid, &format!("⚠️ خواندن سفارش‌ها نشد: <code>{}</code>", esc(&e)), back).await;
                        return true;
                    }
                };
                if rows.is_empty() {
                    {
                        self.edit(chat, mid, "سفارش بازی وجود ندارد ✅", back).await;
                        return true;
                    }
                }
                let txt: Vec<String> = rows
                    .iter()
                    .map(|o| {
                        format!(
                            "#{} · {} · {} · {} · <code>{}</code>",
                            o.0, o.1, o.2, o.3, o.4
                        )
                    })
                    .collect();
                let mut kb: Kb = rows
                    .iter()
                    .filter(|o| o.3 != "waiting")
                    .map(|o| vec![b(&format!("✅ تأیید #{}", o.0), &format!("ap:{}", o.0))])
                    .collect();
                kb.push(vec![b("⬅️ پنل مدیریت", "adm")]);
                {
                    self.edit(
                        chat,
                        mid,
                        &format!("🧾 <b>سفارش‌های باز</b>\n\n{}", txt.join("\n")),
                        Some(ik(kb)),
                    )
                    .await;
                    true
                }
            }
            "a:search" => {
                set_wait(Wait::Search);
                {
                    self.edit(
                        chat,
                        mid,
                        "🔍 نام کاربری، شناسه یا آیدی تلگرام را بفرستید:",
                        back,
                    )
                    .await;
                    true
                }
            }
            "a:camp" => {
                self.camp_view(chat, mid).await;
                true
            }
            "a:gift" => {
                let txt = "🎁 <b>هدیه‌ی حجم و زمان</b>\n\n▫️ همه: اشتراک‌های فعال، بدون تست‌ها\n▫️ یک نفر: از صفحه‌ی همان کاربر\n▫️ برای هر کاربر ربات یک پیام می‌رود\n\n👇 برای چه کسی؟";
                let kb = ik(vec![
                    vec![
                        b("👥 هدیه به همه", "gf:all"),
                        b("👤 هدیه به یک نفر", "a:search"),
                    ],
                    vec![b("📝 متن پیام هدیه", "tv:txt_gift")],
                    vec![b("⬅️ پنل مدیریت", "adm")],
                ]);
                self.edit(chat, mid, txt, Some(kb)).await;
                true
            }
            "a:mk" => {
                set_wait(Wait::Make);
                {
                    self.edit(chat, mid, "➕ <b>اشتراک تازه</b>\n\n▫️ قالب: <code>گیگ روز کاربر [نام]</code>\n▫️ مثال: <code>50 30 2 ali</code>\n\n👇 بفرستید:", back).await;
                    true
                }
            }
            "a:plans" => {
                // the plans of single custom purchases (mini app) are not the admin's plans and are never listed
                let mut kb: Kb = self
                    .plans(false)
                    .into_iter()
                    .filter(|(p, _)| !p.custom && !p.gone)
                    .map(|(p, a)| vec![b(&plan_label(&p, a), &format!("pv:{}", p.id))])
                    .collect();
                kb.push(vec![b("➕ افزودن پلن", "pa"), b("📂 دسته‌بندی‌ها", "a:cats")]);
                kb.push(vec![b("⚡ ساخت دوباره‌ی پلن‌ها از جدول قیمت", "pkp")]);
                kb.push(vec![b("⬅️ پنل مدیریت", "adm")]);
                {
                    self.edit(chat, mid, "📦 <b>پلن‌ها</b>\n\n▫️ 🟢 فعال\n▫️ ⚪️ غیرفعال\n\n👇 پلن را برای ویرایش انتخاب کنید:", Some(ik(kb))).await;
                    true
                }
            }
            "pa" => {
                set_wait(Wait::Plan);
                {
                    self.edit(chat, mid, "بفرستید:\n<code>نام | روز | گیگ | تومان | دلار | اتصال | دسته</code>\n(دسته اختیاری است)\nمثلاً:\n<code>یک‌ماهه | 30 | 50 | 150000 | 2.5 | 1 | اقتصادی</code>", back).await;
                    true
                }
            }
            "a:cats" => {
                let cats = self.categories();
                let mut kb: Kb = cats
                    .iter()
                    .enumerate()
                    .map(|(i, (c, n))| {
                        vec![b(&format!("📂 {} · {} پلن", c, n), &format!("ck:{}", i))]
                    })
                    .collect();
                kb.push(vec![b("📦 پلن‌ها", "a:plans")]);
                kb.push(vec![b("⬅️ پنل مدیریت", "adm")]);
                let txt = if cats.is_empty() {
                    "📂 <b>دسته‌بندی‌ها</b>\n\n▫️ هنوز دسته‌ای نیست.\n▫️ دسته از صفحه‌ی هر پلن ساخته می‌شود."
                } else {
                    "📂 <b>دسته‌بندی‌ها</b>\n\n👇 دسته را برای تغییر نام یا حذف انتخاب کنید:"
                };
                self.edit(chat, mid, txt, Some(ik(kb))).await;
                true
            }
            "a:ui" => {
                let mini = crate::miniapp::url(&self.app);
                let mut rows: Kb = vec![];
                if mini.starts_with("https://") {
                    rows.push(vec![b(
                        "🎨 مدیریت دکمه‌ها (ایموجی پریمیوم)",
                        &format!("webapp:miniapp:{}?admin=btns", mini),
                    )]);
                }
                let kb = ik(rows
                    .into_iter()
                    .chain([
                        vec![b("🔘 متن دکمه‌ها", "a:btns"), b("📝 متن پیام‌ها", "a:txts")],
                        vec![b("🔗 لینک‌ها", "a:links"), b("🎬 آموزش‌ها", "a:guides")],
                        vec![b("⬅️ پنل مدیریت", "adm")],
                    ])
                    .collect());
                self.edit(
                    chat,
                    mid,
                    "🎨 <b>دکمه‌ها و متن‌ها</b>\n\n👇 چه چیزی را عوض می‌کنید؟",
                    Some(kb),
                )
                .await;
                true
            }
            "a:btns" => {
                let mut kb: Kb = BTNS
                    .iter()
                    .map(|(k, _, _)| {
                        let hidden = MAIN_BTNS.contains(k) && db.on(&format!("hide_{}", k));
                        vec![b(
                            &format!("{}{}", if hidden { "🚫 " } else { "" }, self.bt(k)),
                            &format!("bv:{}", k),
                        )]
                    })
                    .collect();
                // the mini app's button manager first: every button with its premium emoji, colour and a live preview
                let mini = crate::miniapp::url(&self.app);
                if mini.starts_with("https://") {
                    kb.insert(
                        0,
                        vec![b(
                            "🎨 مدیریت دکمه‌ها (ایموجی پریمیوم، رنگ، نمونه)",
                            &format!("webapp:miniapp:{}?admin=btns", mini),
                        )],
                    );
                }
                kb.push(vec![b("⬅️ دکمه‌ها و متن‌ها", "a:ui")]);
                self.edit(
                    chat,
                    mid,
                    "🔘 <b>دکمه‌ها</b>\n\n▫️ 🚫 یعنی پنهان\n\n👇 دکمه را انتخاب کنید:",
                    Some(ik(kb)),
                )
                .await;
                true
            }
            "a:txts" => {
                let mut kb: Kb = TEXTS
                    .iter()
                    .map(|(k, _, title)| vec![b(&format!("📝 {}", title), &format!("tv:{}", k))])
                    .collect();
                kb.push(vec![b("⬅️ دکمه‌ها و متن‌ها", "a:ui")]);
                self.edit(
                    chat,
                    mid,
                    "📝 <b>متن پیام‌ها</b>\n\n👇 پیام را انتخاب کنید:",
                    Some(ik(kb)),
                )
                .await;
                true
            }
            "a:apps" => {
                self.waits
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&uid);
                let (t, kb) = self.apps_view();
                self.edit(chat, mid, &t, Some(kb)).await;
                true
            }
            // the admin sends the app's files: arm64, then armv7, then Windows (each can be skipped)
            "aup" => {
                set_wait(Wait::AppFile(0));
                self.edit(chat, mid, &app_step_text(0), Some(app_step_kb()))
                    .await;
                true
            }
            "askip" => {
                let next = match self
                    .waits
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&uid)
                {
                    Some(Wait::AppFile(n)) => n + 1,
                    _ => APP_STEPS.len(),
                };
                if next < APP_STEPS.len() {
                    set_wait(Wait::AppFile(next));
                    self.edit(chat, mid, &app_step_text(next), Some(app_step_kb()))
                        .await;
                } else {
                    self.waits
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&uid);
                    let (t, kb) = self.apps_view();
                    self.edit(chat, mid, &t, Some(kb)).await;
                }
                true
            }
            d if d.starts_with("adel:") => {
                crate::apps::drop_type(&self.app, &d[5..]);
                let (t, kb) = self.apps_view();
                self.edit(chat, mid, &format!("🗑 حذف شد.\n\n{}", t), Some(kb))
                    .await;
                true
            }
            "a:links" => {
                let show = |k: &str| {
                    let v = db.get(k);
                    if v.is_empty() {
                        "تنظیم نشده".to_string()
                    } else {
                        esc(&v)
                    }
                };
                let txt = format!("🔗 <b>لینک‌ها</b>\n\n▫️ اپ اندروید:\n{}\n\n▫️ اپ ویندوز:\n{}\n\n▫️ پشتیبانی:\n{}\n\n▫️ کانال اجباری:\n{}", show("app_link"), show("win_link"), show("support"), show("channel"));
                let kb = ik(vec![
                    vec![
                        b("✏️ لینک دانلود اپ", "set:app_link"),
                        b("✏️ لینک اپ ویندوز", "set:win_link"),
                    ],
                    vec![
                        b("✏️ پشتیبانی", "set:support"),
                        b("✏️ کانال اجباری", "set:channel"),
                    ],
                    vec![b("⬅️ دکمه‌ها و متن‌ها", "a:ui")],
                ]);
                self.edit(chat, mid, &txt, Some(kb)).await;
                true
            }
            "a:guides" => {
                let g = self.guides();
                let mut kb: Kb = g
                    .iter()
                    .enumerate()
                    .map(|(i, x)| {
                        vec![b(
                            &format!(
                                "{}{} · {}",
                                if i == 0 { "⭐️ " } else { "🎬 " },
                                x["title"].as_str().unwrap_or(""),
                                kind_title(x["kind"].as_str().unwrap_or(""))
                            ),
                            &format!("gv:{}", x["id"].as_i64().unwrap_or(0)),
                        )]
                    })
                    .collect();
                kb.push(vec![b("➕ آموزش جدید", "gn")]);
                kb.push(vec![b("⬅️ پنل مدیریت", "adm")]);
                let txt = if g.is_empty() {
                    "🎬 <b>آموزش‌ها</b>\n\n▫️ هنوز آموزشی نیست.\n▫️ با اولین آموزش، دکمه‌اش برای کاربرها روشن می‌شود."
                } else {
                    "🎬 <b>آموزش‌ها</b>\n\n▫️ ⭐️ آموزش اصلی، زیر پیام اشتراک\n\n👇 آموزش را انتخاب کنید:"
                };
                self.edit(chat, mid, txt, Some(ik(kb))).await;
                true
            }
            "gn" => {
                set_wait(Wait::GuideNew);
                self.edit(chat, mid, "🎬 <b>آموزش جدید</b>\n\n▫️ ویدیو، گیف، فایل، عکس یا متن\n▫️ خط اول متن، عنوان آموزش می‌شود\n\n👇 بفرستید:", Some(ik(vec![vec![b("⬅️ آموزش‌ها", "a:guides")]]))).await;
                true
            }
            "a:trial" => {
                self.edit(chat, mid, &format!("🎁 <b>تست رایگان</b>\n\n▫️ تست {}: <b>{} مگابایت · {} ساعت</b>\n▫️ تست اپلیکیشن: <b>{} مگابایت · {} ساعت</b>\n▫️ تخفیف بعد از تست اپ: <b>{}٪ تا {} ساعت</b>", ltr("V2Ray"), db.get("trial_mb"), db.get("trial_hours"), db.get("app_trial_mb"), db.get("app_trial_hours"), db.get("app_offer_pct"), db.get("app_offer_hours")),
                Some(ik(vec![vec![b(&format!("{} روشن/خاموش", self.onoff("trial_on")), "tg:trial_on")],
                    vec![b("✏️ حجم V2Ray", "set:trial_mb"), b("✏️ مدت V2Ray", "set:trial_hours")],
                    vec![b("✏️ حجم VIP اپ", "set:app_trial_mb"), b("✏️ مدت VIP اپ", "set:app_trial_hours")],
                    vec![b("✏️ درصد تخفیف اپ", "set:app_offer_pct"), b("✏️ مهلت تخفیف اپ", "set:app_offer_hours")], vec![b("⬅️ پنل مدیریت", "adm")]]))).await;
                true
            }
            "a:pay" => {
                let rate = match crate::pay::rates(&self.app).await {
                    Some(r) => format!(
                        "\n\n{}\n⭐️ هر استارز ≈ {} تومان",
                        Self::rate_line(&r),
                        crate::pay::group(crate::pay::star_usd(db) * r.usd_toman)
                    ),
                    None => "\n\n⚠️ قیمت لحظه‌ای خوانده نشد؛ TON و استارز فعلاً بسته‌اند.".into(),
                };
                let ton = db.get("ton_address");
                self.edit(chat, mid, &format!("💳 <b>روش‌های پرداخت</b>\n\n▫️ کارت: {}\n▫️ کیف پول TON: <code>{}</code>{}\n\n👇 برای روشن یا خاموش کردن بزنید:",
                    esc(&db.get("card_number")), if ton.trim().is_empty() { "—".into() } else { esc(&ton) }, rate),
                Some(ik(vec![
                    vec![b(&format!("{} کارت", self.onoff("card_on")), "tg:card_on"), b("✏️ شماره", "set:card_number"), b("✏️ نام", "set:card_holder")],
                    vec![b(&format!("{} زرین‌پال", self.onoff("zp_on")), "tg:zp_on"), b("✏️ مرچنت", "set:zp_merchant"), b("✏️ بازگشت", "set:zp_callback")],
                    vec![b(&format!("{} ارزی خودکار", self.onoff("np_on")), "tg:np_on"), b("✏️ API Key", "set:np_key"), b("✏️ ارزها", "set:np_coins")],
                    vec![b(&format!("{} کیف پول", self.onoff("wallet_on")), "tg:wallet_on"), b("✏️ آدرس‌ها", "set:wallet_text")],
                    vec![b(&format!("{} TON خودکار", self.onoff("ton_on")), "tg:ton_on"), b("✏️ آدرس TON", "set:ton_address")],
                    vec![b(&format!("{} استارز", self.onoff("stars_on")), "tg:stars_on"), b("✏️ دلارِ هر استارز", "set:star_usd")],
                    vec![b("⬅️ پنل مدیریت", "adm")]]))).await;
                true
            }
            "a:disc" => {
                let rows: Vec<(String, i64, i64)> =
                    match db.rows("SELECT code,percent,uses_left FROM discounts", [], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                    }) {
                        Ok(v) => v,
                        Err(e) => {
                            self.edit(
                                chat,
                                mid,
                                &format!("⚠️ خواندن کدهای تخفیف نشد: <code>{}</code>", esc(&e)),
                                back,
                            )
                            .await;
                            return true;
                        }
                    };
                let mut kb: Kb = rows
                    .iter()
                    .map(|r| {
                        vec![
                            b(&format!("🎟 {} · {}% · {} بار", r.0, r.1, r.2), "noop"),
                            b("🗑", &format!("dd:{}", r.0)),
                        ]
                    })
                    .collect();
                kb.push(vec![b("➕ کد جدید", "da")]);
                kb.push(vec![b("⬅️ پنل مدیریت", "adm")]);
                {
                    self.edit(chat, mid, "🎟 <b>کدهای تخفیف</b>", Some(ik(kb)))
                        .await;
                    true
                }
            }
            "da" => {
                set_wait(Wait::DiscountAdd);
                {
                    self.edit(
                        chat,
                        mid,
                        "🎟 <b>کد تخفیف تازه</b>\n\n▫️ قالب: <code>کد درصد تعداد</code>\n▫️ مثال: <code>NOWRUZ 20 100</code>\n\n👇 بفرستید:",
                        back,
                    )
                    .await;
                    true
                }
            }
            "a:ref" => {
                self.edit(chat, mid, &format!("👥 <b>دعوت و تخفیف‌ها</b>\n\n▫️ اولین خرید دوست: <b>{} گیگ و {} روز</b>\n▫️ هر خرید دوست: <b>{}% حجم</b>\n▫️ تخفیف خرید اول دوست: <b>{}%</b>\n▫️ بعد از تست ({}): <b>{}% تا {} ساعت</b>\n▫️ بازگشت ({}): <b>{}% تا {} ساعت</b>\n▫️ تمدید به‌موقع: <b>{}% حجم</b>\n\n▫️ 0 یعنی خاموش",
                db.get("ref_gb"), db.get("ref_days"), db.get("ref_pct"), db.get("ref_new_pct"), self.test_code(), db.get("trial_offer_pct"), db.get("trial_offer_hours"),
                self.back_code(), db.get("back_pct"), db.get("back_hours"), db.get("renew_bonus_pct")),
                Some(ik(vec![vec![b("✏️ گیگ اولین خرید", "set:ref_gb"), b("✏️ روز اولین خرید", "set:ref_days")],
                    vec![b("✏️ % هر خرید", "set:ref_pct"), b("✏️ % تخفیف دوست", "set:ref_new_pct")],
                    vec![b("✏️ % بعد از تست", "set:trial_offer_pct"), b("✏️ ساعت آن", "set:trial_offer_hours")],
                    vec![b("✏️ % بازگشت", "set:back_pct"), b("✏️ ساعت آن", "set:back_hours")],
                    vec![b("✏️ % هدیه‌ی تمدید", "set:renew_bonus_pct")], vec![b("⬅️ پنل مدیریت", "adm")]]))).await;
                true
            }
            "a:bc" => {
                set_wait(Wait::Broadcast);
                {
                    self.edit(chat, mid, "📣 پیام را بفرستید (متن، عکس، ویدیو…):", back)
                        .await;
                    true
                }
            }
            "a:bcp" => {
                // use the message the admin pinned in this chat; otherwise ask for one
                let pinned = self
                    .call("getChat", json!({"chat_id": chat}))
                    .await
                    .and_then(|c| c["pinned_message"]["message_id"].as_i64());
                if let Some(pm) = pinned {
                    self.edit(chat, mid, "📌 در حال ارسال و سنجاق برای همه…", None)
                        .await;
                    let n = self.broadcast(chat, pm, true).await;
                    self.send(
                        chat,
                        &format!("📌 برای {} کاربر ارسال و سنجاق شد.", n),
                        Some(self.adm_kb()),
                    )
                    .await;
                    return true;
                }
                set_wait(Wait::BroadcastPin);
                self.edit(
                    chat,
                    mid,
                    "📌 <b>سنجاق برای همه</b>\n\n👇 پیام را بفرستید:",
                    back,
                )
                .await;
                true
            }
            "a:ch" | "a:cht" => {
                if d == "a:cht" {
                    db.set("ch_on", if db.on("ch_on") { "0" } else { "1" });
                }
                let id = db.get("ch_id");
                let txt = format!(
                    "📢 <b>کانال هوشمند</b>\n\n▫️ کانال: {}\n▫️ وضعیت: {}\n▫️ هر <b>{} ساعت</b> یک پست\n▫️ ارسال‌شده: <b>{}</b>\n\n⚠️ ربات باید ادمین کانال باشد.",
                    if id.is_empty() { "تنظیم نشده".to_string() } else { esc(&id) },
                    if db.on("ch_on") { "🟢 روشن" } else { "⚪️ خاموش" },
                    db.get("ch_hours").parse::<i64>().unwrap_or(8), db.get("ch_count").parse::<i64>().unwrap_or(0)
                );
                let kb = ik(vec![
                    vec![
                        b("📝 پست پیشنهادی", "a:chp"),
                        b("🔥 کمپین تخفیف 20%", "a:chc"),
                    ],
                    vec![b(
                        &format!("{} انتشار خودکار", self.onoff("ch_on")),
                        "a:cht",
                    )],
                    vec![b("⬅️ پنل مدیریت", "adm")],
                ]);
                self.edit(chat, mid, &txt, Some(kb)).await;
                true
            }
            "a:chp" => {
                let (kind, text) = crate::channel::make_post(&self.app, "auto");
                db.set("ch_draft", &text);
                db.set("ch_draft_kind", &kind);
                let kb = ik(vec![
                    vec![b("📤 ارسال به کانال", "a:chs"), b("🔄 یکی دیگر", "a:chp")],
                    vec![b("⬅️ کانال هوشمند", "a:ch")],
                ]);
                self.edit(
                    chat,
                    mid,
                    &format!("👁 <b>پیش‌نمایش</b>\n➖➖➖➖➖\n{}", text),
                    Some(kb),
                )
                .await;
                true
            }
            "a:chs" => {
                let back = Some(ik(vec![vec![b("⬅️ کانال هوشمند", "a:ch")]]));
                // the draft is taken once: a second tap (or Telegram sending the tap again) does not post it twice
                let text = db.get("ch_draft");
                if text.trim().is_empty()
                    || !matches!(
                        db.exec(
                            "UPDATE settings SET v='' WHERE k='ch_draft' AND v=?1",
                            &[&text]
                        ),
                        Ok(1)
                    )
                {
                    self.edit(chat, mid, "این پیش‌نویس قبلاً ارسال شده است.", back)
                        .await;
                    return true;
                }
                let r = crate::channel::send_to_channel(&self.app, &text).await;
                if r.is_err() {
                    db.set("ch_draft", &text);
                }
                let msg = match r {
                    Ok(_) => "✅ در کانال منتشر شد.".to_string(),
                    Err(e) => format!("⚠️ <b>در کانال ارسال نشد</b>\n\n▫️ <code>{}</code>\n▫️ ربات باید ادمین کانال باشد.", esc(&e)),
                };
                self.edit(chat, mid, &msg, back).await;
                true
            }
            "a:chc" => {
                let back = Some(ik(vec![vec![b("⬅️ کانال هوشمند", "a:ch")]]));
                let msg = match crate::channel::new_campaign(&self.app, 20, 48, 300) {
                    Ok(code) => {
                        let (_, text) = crate::channel::make_post(&self.app, "offer");
                        match crate::channel::send_to_channel(&self.app, &text).await {
                            Ok(_) => format!("🔥 <b>کد تخفیف در کانال منتشر شد</b>\n\n▫️ کد: <code>{}</code>\n▫️ تخفیف: <b>20%</b>\n▫️ اعتبار: <b>48 ساعت</b>", esc(&code)),
                            Err(e) => format!("⚠️ <b>کد ساخته شد، ولی در کانال ارسال نشد</b>\n\n▫️ کد: <code>{}</code>\n▫️ <code>{}</code>", esc(&code), esc(&e)),
                        }
                    }
                    Err(e) => format!("⚠️ {}", esc(&e)),
                };
                self.edit(chat, mid, &msg, back).await;
                true
            }
            "a:gen" => {
                self.edit(
                    chat,
                    mid,
                    &format!(
                        "⚙️ <b>تنظیمات عمومی</b>\n\n▫️ پشتیبانی: {}\n▫️ کانال اجباری: {}\n▫️ لینک اپ: {}",
                        or_dash(&db.get("support")),
                        or_dash(&db.get("channel")),
                        or_dash(&db.get("app_link"))
                    ),
                    Some(ik(vec![
                        vec![
                            b(&format!("{} فروش", self.onoff("sales_on")), "tg:sales_on"),
                            b(
                                &format!("{} هشدار اتمام", self.onoff("warn_on")),
                                "tg:warn_on",
                            ),
                        ],
                        vec![
                            b("✏️ پشتیبانی", "set:support"),
                            b("✏️ کانال اجباری", "set:channel"),
                        ],
                        vec![
                            b("✏️ لینک اپ", "set:app_link"),
                            b("✏️ خوش‌آمد", "set:welcome"),
                        ],
                        vec![b("🎨 دکمه‌ها و متن‌ها", "a:ui")],
                        vec![b("⬅️ پنل مدیریت", "adm")],
                    ])),
                )
                .await;
                true
            }
            _ => false,
        }
    }

    /// Plan categories (name, number of plans), by name.
    fn categories(&self) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = vec![];
        for (p, _) in self.plans(false) {
            if p.category.is_empty() || p.custom || p.gone {
                continue;
            }
            if let Some(i) = out.iter().position(|c| c.0 == p.category) {
                out[i].1 += 1;
            } else {
                out.push((p.category.clone(), 1));
            }
        }
        out.sort();
        out
    }

    async fn plan_view(&self, chat: i64, mid: i64, id: i64) {
        let Some((p, active)) = self
            .plans(false)
            .into_iter()
            .find(|x| x.0.id == id && !x.0.gone)
        else {
            return self
                .edit(
                    chat,
                    mid,
                    "پلن پیدا نشد.",
                    Some(ik(vec![vec![b("📦 پلن‌ها", "a:plans")]])),
                )
                .await;
        };
        let txt = format!(
            "📦 <b>{}</b>  {}\n\n▫️ سرویس: <b>{}</b>\n▫️ مدت: <b>{} روز</b>\n▫️ حجم: <b>{}</b>\n▫️ قیمت: <b>{} · {}$</b>\n▫️ کاربر: <b>{}</b>\n▫️ کشورها: {}\n▫️ دسته: {}\n▫️ برچسب: {}\n▫️ قیمت خط‌خورده: {}",
            esc(&p.name), if active { "🟢 فعال" } else { "⚪️ غیرفعال" },
            match crate::access::Tier::of_service(&p.service) { crate::access::Tier::Basic => "💠 V2Ray: لینک ساب V2Ray", crate::access::Tier::Pro => "💠 آمنزیا و وایرگارد: بکاپ آمنزیا و کانفیگ وایرگارد", crate::access::Tier::Vip => "👑 Kanki VPN: اپلیکیشن و کد فعال‌سازی" }, p.days,
            if p.gb > 0.0 { gb_fa(p.gb) } else { "نامحدود".into() }, toman(p.toman), p.usd, p.conns,
            if p.countries > 0 { p.countries.to_string() } else { "همه".into() },
            if p.category.is_empty() { "بدون دسته".to_string() } else { esc(&p.category) },
            if p.badge.is_empty() { "—".to_string() } else { esc(&p.badge) },
            if p.old_toman > 0 { toman(p.old_toman) } else { "—".to_string() }
        );
        let e = |f: &str, t: &str| b(t, &format!("pe:{}:{}", id, f));
        let kb = ik(vec![
            vec![e("name", "✏️ نام"), e("days", "✏️ مدت (روز)")],
            vec![e("gb", "✏️ حجم (گیگ)"), e("conns", "✏️ تعداد کاربر")],
            vec![e("toman", "✏️ قیمت تومان"), e("usd", "✏️ قیمت دلار")],
            vec![e("countries", "✏️ تعداد کشور"), e("category", "📂 دسته")],
            vec![e("badge", "🏷 برچسب"), e("old_toman", "✏️ قیمت خط‌خورده")],
            vec![b(
                match crate::access::Tier::of_service(&p.service) {
                    crate::access::Tier::Basic => "🔁 تبدیل به 💠 آمنزیا و وایرگارد",
                    crate::access::Tier::Pro => "🔁 تبدیل به 👑 Kanki VPN",
                    crate::access::Tier::Vip => "🔁 تبدیل به 💠 V2Ray",
                },
                &format!("psw:{}", id),
            )],
            // a custom purchase's plan has no on/off (it is never on sale, only payable once)
            if p.custom {
                vec![b("🗑 حذف", &format!("pd:{}", id))]
            } else {
                vec![
                    b(
                        if active {
                            "⏸ غیرفعال کن"
                        } else {
                            "▶️ فعال کن"
                        },
                        &format!("pt:{}", id),
                    ),
                    b("🗑 حذف", &format!("pd:{}", id)),
                ]
            },
            vec![b("⬅️ پلن‌ها", "a:plans")],
        ]);
        self.edit(chat, mid, &txt, Some(kb)).await;
    }

    async fn cat_view(&self, chat: i64, mid: i64, i: usize) {
        let cats = self.categories();
        let Some((name, n)) = cats.get(i).cloned() else {
            return self
                .edit(
                    chat,
                    mid,
                    "دسته پیدا نشد.",
                    Some(ik(vec![vec![b("📂 دسته‌بندی‌ها", "a:cats")]])),
                )
                .await;
        };
        let plans: Vec<String> = self
            .plans(false)
            .into_iter()
            .filter(|x| x.0.category == name && !x.0.custom && !x.0.gone)
            .map(|x| format!("• {}", esc(&x.0.name)))
            .collect();
        let kb = ik(vec![
            vec![
                b("✏️ تغییر نام", &format!("cr:{}", i)),
                b("🗑 حذف دسته", &format!("cx:{}", i)),
            ],
            vec![b("⬅️ دسته‌بندی‌ها", "a:cats")],
        ]);
        self.edit(
            chat,
            mid,
            &format!(
                "📂 <b>{}</b> · {} پلن\n\n{}\n\n▫️ با حذف دسته، پلن‌ها می‌مانند.",
                esc(&name),
                n,
                plans.join("\n")
            ),
            Some(kb),
        )
        .await;
    }

    /// Every customer button, two in a row, as customers see them, to each admin of the bot (the panel's
    /// «Send a preview»); Telegram's error when it refuses a premium emoji. How many admins got it.
    pub async fn preview_buttons(&self, only: Option<i64>) -> Result<usize, String> {
        let btns: Vec<(String, String)> = BTNS
            .iter()
            .map(|(k, _, _)| b(&self.bt(k), &format!("bv:{}", k)))
            .collect();
        let kb = ik(btns.chunks(2).map(|c| c.to_vec()).collect());
        let mut sent = 0;
        let mut last = String::from("the bot has no admin");
        for a in self.admins.iter().filter(|a| only.is_none_or(|o| o == **a)) {
            let body = json!({"chat_id": a, "text": "👁 <b>پیش‌نمایش دکمه‌ها</b>\n\n👇 دکمه را برای تنظیم بزنید:", "parse_mode": "HTML", "reply_markup": kb});
            match self.call_strict("sendMessage", body).await {
                Ok(_) => sent += 1,
                Err(e) => last = e,
            }
        }
        if sent == 0 {
            Err(last)
        } else {
            Ok(sent)
        }
    }

    /// The panel's «Set from Telegram»: each admin's next message gives button `k` its premium emoji
    pub async fn ask_icon(&self, k: &str, only: Option<i64>) -> Result<usize, String> {
        if !BTNS.iter().any(|x| x.0 == k) {
            return Err("unknown button".into());
        }
        let mut sent = 0;
        for a in self.admins.iter().filter(|a| only.is_none_or(|o| o == **a)) {
            self.waits
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(*a, Wait::Icon(k.to_string()));
            let t = format!(
                "⭐️ <b>ایموجی پریمیوم برای «{}»</b>\n\n👇 یک ایموجی پریمیوم بفرستید:",
                esc(&self.bt(k))
            );
            if self
                .send(
                    *a,
                    &t,
                    Some(ik(vec![vec![b("⬅️ انصراف", &format!("bv:{}", k))]])),
                )
                .await
                .is_some()
            {
                sent += 1;
            }
        }
        if sent == 0 {
            Err(
                "the bot could not message its admins (start the bot from your Telegram first)"
                    .into(),
            )
        } else {
            Ok(sent)
        }
    }

    /// Sends a sample of button `k` with premium emoji `id` and saves the emoji only when Telegram took it
    async fn try_icon(&self, chat: i64, k: &str, id: &str) -> bool {
        if !crate::buttons::valid_id(id) {
            return false;
        }
        let btn = json!({"text": crate::buttons::without_lead_emoji(&self.bt(k)), "callback_data": format!("bv:{}", k), "icon_custom_emoji_id": id});
        let body = json!({"chat_id": chat, "text": "👁 <b>نمونه‌ی دکمه</b> (مشتری همین را می‌بیند):", "parse_mode": "HTML", "reply_markup": {"inline_keyboard": [[btn]]}});
        match self.call_strict("sendMessage", body).await {
            Ok(_) => {
                crate::buttons::set_icon(self.db(), k, Some(id));
                self.send(chat, "✅ ایموجی پریمیوم ذخیره شد.", None).await;
                true
            }
            Err(why) => {
                self.send(chat, &format!("⚠️ <b>تلگرام این ایموجی را قبول نکرد</b>\n\n▫️ دلیل: <code>{}</code>\n▫️ سازنده‌ی ربات باید تلگرام پریمیوم داشته باشد.", esc(&why)), None).await;
                false
            }
        }
    }

    async fn btn_view(&self, chat: i64, mid: i64, k: &str) {
        let Some((_, def, place)) = BTNS.iter().find(|t| t.0 == k).cloned() else {
            return;
        };
        let main = MAIN_BTNS.contains(&k);
        let hidden = main && self.db().on(&format!("hide_{}", k));
        let icon = crate::buttons::icons(self.db()).get(k).cloned();
        let sk = crate::buttons::style_key(k);
        let colour = sk.map(|s| match self.style_of(s).as_str() {
            "success" => "🟢 سبز",
            "primary" => "🔵 آبی",
            "danger" => "🔴 قرمز",
            _ => "⚪️ ساده",
        });
        let mut txt = format!("🔘 <b>دکمه</b>\n\n▫️ متن: <b>{}</b>\n▫️ پیش‌فرض: {}\n▫️ جا: {}\n▫️ ایموجی پریمیوم: {}{}",
            esc(&self.bt(k)), esc(def), place,
            if icon.is_some() { "دارد (نمونه‌اش همین دکمه‌ی پایین است)" } else { "ندارد" },
            colour.map(|c| format!("\n🎨 رنگ: {}{}", c, if sk != Some(k) { " (مشترک با دکمه‌های هم‌گروه)" } else { "" })).unwrap_or_default());
        if main {
            txt.push_str(&format!(
                "\nوضعیت: {}",
                if hidden {
                    "🚫 پنهان"
                } else {
                    "👁 نمایش"
                }
            ));
        }
        if k == "guide" || k == "guide_acc" {
            txt.push_str("\n\n⚠️ بدون آموزش، این دکمه دیده نمی‌شود.");
        }
        // the button itself first: with its premium emoji and colour, the same as customers see it
        let mut rows: Kb = vec![vec![b(&self.bt(k), &format!("bv:{}", k))]];
        rows.push(vec![
            b("✏️ متن جدید", &format!("set:btn_{}", k)),
            b("↩️ پیش‌فرض", &format!("rs:btn_{}", k)),
        ]);
        let mut er = vec![b(
            if icon.is_some() {
                "⭐️ عوض کردن ایموجی پریمیوم"
            } else {
                "⭐️ ایموجی پریمیوم"
            },
            &format!("bic:{}", k),
        )];
        if icon.is_some() {
            er.push(b("🗑 حذف ایموجی", &format!("bix:{}", k)));
        }
        rows.push(er);
        if sk.is_some() {
            rows.push(vec![
                b("🟢", &format!("@success@bsc:{}:success", k)),
                b("🔵", &format!("@primary@bsc:{}:primary", k)),
                b("🔴", &format!("@danger@bsc:{}:danger", k)),
                b("⚪️", &format!("bsc:{}:none", k)),
                b("↩️", &format!("bsc:{}:", k)),
            ]);
        }
        if main {
            rows.push(vec![b(
                if hidden {
                    "👁 نمایش بده"
                } else {
                    "🚫 پنهان کن"
                },
                &format!("hd:{}", k),
            )]);
        }
        rows.push(vec![b("⬅️ متن دکمه‌ها", "a:btns")]);
        self.edit(chat, mid, &txt, Some(ik(rows))).await;
    }

    async fn txt_view(&self, chat: i64, mid: i64, k: &str) {
        let Some((_, _, title)) = TEXTS.iter().find(|t| t.0 == k).cloned() else {
            return;
        };
        let kb = ik(vec![
            vec![
                b("✏️ متن جدید", &format!("set:{}", k)),
                b("↩️ پیش‌فرض", &format!("rs:{}", k)),
            ],
            vec![b("⬅️ متن پیام‌ها", "a:txts")],
        ]);
        self.edit(chat, mid, &format!("📝 <b>{}</b>\n➖➖➖➖➖\n{}\n➖➖➖➖➖\nمی‌توانید از &lt;b&gt;پررنگ&lt;/b&gt; و &lt;code&gt;کد&lt;/code&gt; هم استفاده کنید.", title, self.tx(k)), Some(kb)).await;
    }

    async fn guide_view(&self, chat: i64, mid: i64, id: i64) {
        let g = self.guides();
        let Some(pos) = g.iter().position(|x| x["id"].as_i64() == Some(id)) else {
            return self
                .edit(
                    chat,
                    mid,
                    "آموزش پیدا نشد.",
                    Some(ik(vec![vec![b("⬅️ آموزش‌ها", "a:guides")]])),
                )
                .await;
        };
        let x = &g[pos];
        let cap = x["caption"].as_str().unwrap_or("");
        let pins: Vec<String> = x["for"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|t| t.as_str())
                    .filter_map(|t| t.split_once(':'))
                    .map(|(a, o)| how_target_title(a, o))
                    .collect()
            })
            .unwrap_or_default();
        let txt = format!(
            "🎬 <b>{}</b>{}\n\n▫️ نوع: {}\n▫️ متن: {}\n▫️ در راهنمای اتصال: {}",
            esc(x["title"].as_str().unwrap_or("")),
            if pos == 0 {
                "  ⭐️ (آموزش اتصال اصلی)"
            } else {
                ""
            },
            kind_title(x["kind"].as_str().unwrap_or("")),
            if cap.trim().is_empty() {
                "— (عنوان نشان داده می‌شود)".to_string()
            } else {
                esc(cap)
            },
            if pins.is_empty() {
                "— (فقط در فهرست آموزش‌ها)".to_string()
            } else {
                pins.join("، ")
            }
        );
        let mut rows: Kb = vec![
            vec![b("▶️ پیش‌نمایش", &format!("gp:{}", id))],
            vec![
                b("✏️ عنوان", &format!("gt:{}", id)),
                b("✏️ متن زیر آموزش", &format!("gc:{}", id)),
            ],
            vec![b("🔄 جایگزینی ویدیو/فایل", &format!("gr:{}", id))],
            vec![b(
                "📌 کجای راهنمای اتصال نشان داده شود",
                &format!("gw:{}", id),
            )],
        ];
        if pos > 0 {
            rows.push(vec![b(
                "⭐️ آموزش اصلی کن (اول فهرست)",
                &format!("gu:{}", id),
            )]);
        }
        rows.push(vec![b("🗑 حذف", &format!("gx:{}", id))]);
        rows.push(vec![b("⬅️ آموزش‌ها", "a:guides")]);
        self.edit(chat, mid, &txt, Some(ik(rows))).await;
    }

    async fn admin_cb(&self, uid: i64, chat: i64, mid: i64, d: &str) {
        if self.admin_view(uid, chat, mid, d).await {
            return;
        }
        let db = self.db();
        let back = Some(ik(vec![vec![b("⬅️ پنل مدیریت", "adm")]]));
        let set_wait = |w: Wait| {
            self.waits
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(uid, w);
        };
        let (head, rest) = d.split_once(':').unwrap_or((d, ""));
        // the key comes from the button's data: only the bot's own settings, never the panel's (api_key, 2FA, …)
        if matches!(head, "tg" | "set" | "rs") && !bot_key(rest) {
            return;
        }
        match head {
            "tg" => {
                db.set(rest, if db.on(rest) { "0" } else { "1" });
                let to = match rest {
                    "trial_on" => "a:trial",
                    "sales_on" | "warn_on" => "a:gen",
                    _ => "a:pay",
                };
                self.admin_view(uid, chat, mid, to).await;
            }
            "set" => {
                set_wait(Wait::Set(rest.to_string()));
                let cur = if let Some(k) = rest.strip_prefix("btn_") {
                    self.bt(k)
                } else if is_text_key(rest) {
                    self.tx(rest)
                } else {
                    db.get(rest)
                };
                let to = match rest.strip_prefix("btn_") {
                    Some(k) => format!("bv:{}", k),
                    None if is_text_key(rest) => format!("tv:{}", rest),
                    None => back_view(rest).to_string(),
                };
                self.edit(
                    chat,
                    mid,
                    &format!(
                        "✏️ <b>{}</b>\n\n▫️ مقدار فعلی:\n<code>{}</code>\n\n👇 مقدار جدید را بفرستید:",
                        key_title(rest),
                        esc(&cur)
                    ),
                    Some(ik(vec![vec![b("⬅️ انصراف", &to)]])),
                )
                .await;
            }
            "rs" => {
                db.set(rest, "");
                match rest.strip_prefix("btn_") {
                    Some(k) => self.btn_view(chat, mid, k).await,
                    None => self.txt_view(chat, mid, rest).await,
                }
            }
            // only a main-menu button can be hidden (any other text in a button would write a setting of its own)
            "hd" if MAIN_BTNS.contains(&rest) => {
                let k = format!("hide_{}", rest);
                db.set(&k, if db.on(&k) { "0" } else { "1" });
                self.btn_view(chat, mid, rest).await;
            }
            "bv" => self.btn_view(chat, mid, rest).await,
            "bic" if BTNS.iter().any(|x| x.0 == rest) => {
                set_wait(Wait::Icon(rest.to_string()));
                self.edit(chat, mid, &format!("⭐️ <b>ایموجی پریمیوم برای «{}»</b>\n\n▫️ سازنده‌ی ربات باید تلگرام پریمیوم داشته باشد.\n\n👇 یک ایموجی پریمیوم بفرستید:", esc(&self.bt(rest))),
                    Some(ik(vec![vec![b("⬅️ انصراف", &format!("bv:{}", rest))]]))).await;
            }
            "bix" => {
                crate::buttons::set_icon(db, rest, None);
                self.btn_view(chat, mid, rest).await;
            }
            "bsc" => {
                let (k, st) = rest.split_once(':').unwrap_or((rest, ""));
                if let (Some(sk), true) = (
                    crate::buttons::style_key(k),
                    ["", "success", "primary", "danger", "none"].contains(&st),
                ) {
                    db.set(&format!("bst_{}", sk), st);
                }
                self.btn_view(chat, mid, k).await;
            }
            "tv" => self.txt_view(chat, mid, rest).await,
            "pv" => self.plan_view(chat, mid, rest.parse().unwrap_or(0)).await,
            "pe" => {
                let (id, f) = rest.split_once(':').unwrap_or(("0", ""));
                let id: i64 = id.parse().unwrap_or(0);
                let hint = match f {
                    "name" => "نام جدید پلن",
                    "days" => "مدت به روز (مثلاً 30)",
                    "gb" => "حجم به گیگ (0 = نامحدود)",
                    "conns" => "تعداد کاربر همزمان",
                    "toman" => "قیمت به تومان (فقط عدد)",
                    "usd" => "قیمت به دلار (مثلاً 2.5؛ 0 = بدون پرداخت ارزی)",
                    "countries" => "تعداد کشور (0 = همه‌ی سرورها)",
                    "category" => "اسم دسته (برای «بدون دسته» یک خط تیره - بفرستید)",
                    "badge" => {
                        "برچسب پلن در فروشگاه (مثلاً 🔥 پیشنهاد ویژه؛ برای حذف یک خط تیره - بفرستید)"
                    }
                    "old_toman" => "قیمت خط‌خورده به تومان (بالاتر از قیمت اصلی؛ 0 = بدون آن)",
                    _ => return,
                };
                let mut msg = format!("✏️ {} را بفرستید.", hint);
                if f == "category" {
                    let cats: Vec<String> = self
                        .categories()
                        .into_iter()
                        .map(|c| format!("<code>{}</code>", esc(&c.0)))
                        .collect();
                    if !cats.is_empty() {
                        msg.push_str(&format!("\n\nدسته‌های فعلی: {}", cats.join("، ")));
                    }
                }
                set_wait(Wait::PlanField(id, f.to_string()));
                self.edit(
                    chat,
                    mid,
                    &msg,
                    Some(ik(vec![vec![b("⬅️ انصراف", &format!("pv:{}", id))]])),
                )
                .await;
            }
            "pkp" => {
                let pr = crate::shop::pricing(db);
                let mut list = vec![];
                for (_, name, _, _, _, t, badge, _) in crate::shop::standard_plans(&pr) {
                    list.push(format!(
                        "• {} · {}{}",
                        esc(&name),
                        toman(t),
                        if badge.is_empty() {
                            String::new()
                        } else {
                            format!(" · {}", badge)
                        }
                    ));
                }
                self.edit(chat, mid, &format!("⚡ <b>پلن‌های منتخب</b>\n\n{}\n\n▫️ پلن‌های فعلی کنار می‌روند.\n▫️ سفارش‌ها و اشتراک‌ها دست نمی‌خورند.\n▫️ این <b>{}</b> پلن اضافه می‌شود.\n\n👇 ادامه می‌دهید؟", list.join("\n"), list.len()),
                    Some(ik(vec![vec![b("✅ بله، جایگزین کن", "pkpy")], vec![b("⬅️ نه", "a:plans")]]))).await;
            }
            "pkpy" => {
                let n = crate::shop::load_standard(db);
                let msg = if n > 0 {
                    format!("✅ {} پلن منتخب اضافه شد و پلن‌های قبلی کنار رفتند.", n)
                } else {
                    "⚠️ جایگزینی انجام نشد؛ هیچ پلنی تغییر نکرد.".to_string()
                };
                self.edit(
                    chat,
                    mid,
                    &msg,
                    Some(ik(vec![vec![b("📦 پلن‌ها", "a:plans")]])),
                )
                .await;
            }
            "psw" => {
                // the plan's tier: basic -> pro -> vip -> basic (accounts already sold keep what they have)
                let id: i64 = rest.parse().unwrap_or(0);
                // a listed plan only: a custom purchase or an upgrade invoice (2) keeps the tier it was sold at
                if let Err(e) = db.exec("UPDATE plans SET service=CASE COALESCE(service,'vip') WHEN 'basic' THEN 'pro' WHEN 'pro' THEN 'vip' ELSE 'basic' END WHERE id=?1 AND COALESCE(active,1) IN (0,1)", &[&id]) {
                    eprintln!("bot: plan {} tier not changed: {}", id, e);
                }
                self.plan_view(chat, mid, id).await;
            }
            "pt" => {
                let id: i64 = rest.parse().unwrap_or(0);
                // only on (1) and off (0): a custom purchase's plan (2) would become -1
                let done = db.exec(
                    "UPDATE plans SET active=1-active WHERE id=?1 AND active IN (0,1)",
                    &[&id],
                );
                if let Err(e) = done {
                    return self
                        .edit(
                            chat,
                            mid,
                            &format!("⚠️ پلن عوض نشد: <code>{}</code>", esc(&e)),
                            Some(ik(vec![vec![b("📦 پلن‌ها", "a:plans")]])),
                        )
                        .await;
                }
                self.plan_view(chat, mid, id).await;
            }
            "pd" => {
                let id: i64 = rest.parse().unwrap_or(0);
                self.edit(
                    chat,
                    mid,
                    "⚠️ این پلن حذف شود؟",
                    Some(ik(vec![
                        vec![b("🗑 بله، حذف کن", &format!("pdy:{}", id))],
                        vec![b("⬅️ نه", &format!("pv:{}", id))],
                    ])),
                )
                .await;
            }
            "pdy" => {
                let id: i64 = rest.parse().unwrap_or(0);
                match db.immediate(|c| crate::plans::remove(c, Some(id))) {
                    Ok(_) => {
                        self.admin_view(uid, chat, mid, "a:plans").await;
                    }
                    Err(e) => {
                        self.edit(
                            chat,
                            mid,
                            &format!("⚠️ پلن حذف نشد: <code>{}</code>", esc(&e)),
                            Some(ik(vec![vec![b("📦 پلن‌ها", "a:plans")]])),
                        )
                        .await
                    }
                }
            }
            "ck" => {
                self.cat_view(chat, mid, rest.parse().unwrap_or(usize::MAX))
                    .await
            }
            "cr" | "cx" => {
                let Some((name, _)) = self
                    .categories()
                    .get(rest.parse().unwrap_or(usize::MAX))
                    .cloned()
                else {
                    self.admin_view(uid, chat, mid, "a:cats").await;
                    return;
                };
                if head == "cx" {
                    let done = db.exec("UPDATE plans SET category='' WHERE category=?1", &[&name]);
                    if let Err(e) = done {
                        return self
                            .edit(
                                chat,
                                mid,
                                &format!("⚠️ دسته حذف نشد: <code>{}</code>", esc(&e)),
                                Some(ik(vec![vec![b("⬅️ دسته‌بندی‌ها", "a:cats")]])),
                            )
                            .await;
                    }
                    self.admin_view(uid, chat, mid, "a:cats").await;
                    return;
                }
                set_wait(Wait::CatRename(name.clone()));
                self.edit(
                    chat,
                    mid,
                    &format!("✏️ اسم جدید دسته‌ی «{}» را بفرستید.", esc(&name)),
                    Some(ik(vec![vec![b("⬅️ انصراف", "a:cats")]])),
                )
                .await;
            }
            "gv" => self.guide_view(chat, mid, rest.parse().unwrap_or(0)).await,
            "gp" => {
                if let Some(g) = self.guide(rest.parse().unwrap_or(0)) {
                    self.send_guide(chat, &g).await;
                }
            }
            "gt" | "gc" | "gr" => {
                let id: i64 = rest.parse().unwrap_or(0);
                let (w, msg) = match head {
                    "gt" => (
                        Wait::GuideTitle(id),
                        "✏️ عنوان جدید آموزش را بفرستید (روی دکمه‌ی فهرست آموزش‌ها نشان داده می‌شود).",
                    ),
                    "gc" => (
                        Wait::GuideCap(id),
                        "✏️ متن زیر آموزش را بفرستید. برای پاک کردن، یک خط تیره - بفرستید.",
                    ),
                    _ => (
                        Wait::GuideFile(id),
                        "🔄 ویدیو (یا گیف، فایل، عکس یا متن) جدید را بفرستید.",
                    ),
                };
                set_wait(w);
                self.edit(
                    chat,
                    mid,
                    msg,
                    Some(ik(vec![vec![b("⬅️ انصراف", &format!("gv:{}", id))]])),
                )
                .await;
            }
            // where a tutorial shows in the connection guide: a switch per app and device
            "gw" | "gwt" => {
                let mut parts = rest.split(':');
                let id: i64 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
                if head == "gwt" {
                    let t = format!(
                        "{}:{}",
                        parts.next().unwrap_or(""),
                        parts.next().unwrap_or("")
                    );
                    if HOW_TARGETS.iter().any(|x| format!("{}:{}", x.0, x.1) == t) {
                        let mut list: Vec<Value> = self
                            .guide(id)
                            .and_then(|g| g["for"].as_array().cloned())
                            .unwrap_or_default();
                        if list.iter().any(|x| x.as_str() == Some(t.as_str())) {
                            list.retain(|x| x.as_str() != Some(t.as_str()));
                        } else {
                            list.push(json!(t));
                        }
                        self.guide_set(id, "for", Value::Array(list));
                    }
                }
                let Some(g) = self.guide(id) else { return };
                let on = |t: &str| {
                    g["for"]
                        .as_array()
                        .map(|a| a.iter().any(|x| x.as_str() == Some(t)))
                        .unwrap_or(false)
                };
                let mut rows: Kb = HOW_TARGETS
                    .chunks(2)
                    .map(|c| {
                        c.iter()
                            .map(|(a, o)| {
                                let t = format!("{}:{}", a, o);
                                b(
                                    &format!(
                                        "{} {}",
                                        if on(&t) { "✅" } else { "▫️" },
                                        how_target_title(a, o)
                                    ),
                                    &format!("gwt:{}:{}", id, t),
                                )
                            })
                            .collect()
                    })
                    .collect();
                rows.push(vec![b("⬅️ همین آموزش", &format!("gv:{}", id))]);
                self.edit(chat, mid, &format!("📌 <b>{}</b>\n\n▫️ در راهنمای اتصالِ برنامه‌های روشن، این آموزش هم فرستاده می‌شود.\n\n👇 برنامه‌ها را انتخاب کنید:", esc(g["title"].as_str().unwrap_or(""))), Some(ik(rows))).await;
            }
            "gu" => {
                let id: i64 = rest.parse().unwrap_or(0);
                self.edit_guides(|g| {
                    if let Some(pos) = g.iter().position(|x| x["id"].as_i64() == Some(id)) {
                        let x = g.remove(pos);
                        g.insert(0, x);
                    }
                });
                self.guide_view(chat, mid, id).await;
            }
            "gx" => {
                let id: i64 = rest.parse().unwrap_or(0);
                self.edit(
                    chat,
                    mid,
                    "⚠️ این آموزش حذف شود؟",
                    Some(ik(vec![
                        vec![b("🗑 بله، حذف کن", &format!("gxy:{}", id))],
                        vec![b("⬅️ نه", &format!("gv:{}", id))],
                    ])),
                )
                .await;
            }
            "gxy" => {
                let id: i64 = rest.parse().unwrap_or(0);
                self.edit_guides(|g| g.retain(|x| x["id"].as_i64() != Some(id)));
                self.admin_view(uid, chat, mid, "a:guides").await;
            }
            "cq" => self.camp_cb(uid, chat, mid, rest).await,
            "gf" if rest == "all" => {
                set_wait(Wait::Gift(0));
                self.edit(
                    chat,
                    mid,
                    &gift_prompt("همه‌ی کاربران فعال"),
                    Some(ik(vec![vec![b("⬅️ انصراف", "a:gift")]])),
                )
                .await;
            }
            "gfy" => {
                // taken once: a second tap on "yes" gives nothing more
                let Some((days, gb, why)) = self
                    .gifts
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&uid)
                else {
                    return self
                        .edit(
                            chat,
                            mid,
                            "این هدیه قبلاً داده شده یا لغو شده است.",
                            Some(ik(vec![vec![b("⬅️ هدیه", "a:gift")]])),
                        )
                        .await;
                };
                self.edit(
                    chat,
                    mid,
                    "⏳ در حال اضافه کردن هدیه و فرستادن پیام‌ها…",
                    None,
                )
                .await;
                let targets = self.gift_targets(days, gb);
                let (n, sent) = self.give_gift(&targets, days, gb, &why).await;
                self.edit(chat, mid, &format!("✅ هدیه داده شد\n\n{}\n👥 سرویس‌ها: <b>{}</b>\n✉️ پیام در تلگرام: <b>{}</b> نفر", gift_text(days, gb), n, sent),
                    Some(ik(vec![vec![b("⬅️ پنل مدیریت", "adm")]]))).await;
            }
            "dd" => {
                let done = db.exec("DELETE FROM discounts WHERE code=?1", &[&rest]);
                if let Err(e) = done {
                    return self
                        .edit(
                            chat,
                            mid,
                            &format!("⚠️ کد حذف نشد: <code>{}</code>", esc(&e)),
                            Some(ik(vec![vec![b("🎟 کدها", "a:disc")]])),
                        )
                        .await;
                }
                self.admin_view(uid, chat, mid, "a:disc").await;
            }
            "u" => {
                let (act, id) = rest.split_once(':').unwrap_or(("", "0"));
                let id: i64 = id.parse().unwrap_or(0);
                let r: Result<(), String> = match act {
                    "gft" => {
                        let who = db.user(id).map(|u| u.username).unwrap_or_default();
                        set_wait(Wait::Gift(id));
                        return self
                            .edit(
                                chat,
                                mid,
                                &gift_prompt(&esc(&who)),
                                Some(ik(vec![vec![b("⬅️ انصراف", &format!("u:inf:{}", id))]])),
                            )
                            .await;
                    }
                    "ext" => {
                        set_wait(Wait::Extend(id));
                        return self
                            .edit(
                                chat,
                                mid,
                                "بفرستید: <code>روز گیگ</code> (مثلاً <code>30 50</code>)",
                                back,
                            )
                            .await;
                    }
                    "rst" => db
                        .exec(
                            "UPDATE users SET used_bytes=0, warned=0 WHERE id=?1",
                            &[&id],
                        )
                        .map(|_| ()),
                    "tgl" => db
                        .exec("UPDATE users SET enabled=1-enabled WHERE id=?1", &[&id])
                        .map(|_| ()),
                    // the same as the panel's «new link»: new keys too, so the old configs stop working
                    "rgn" => {
                        crate::api::user_action(&self.app, id, "regen", &serde_json::Value::Null)
                    }
                    "del" => {
                        return self
                            .edit(
                                chat,
                                mid,
                                "⚠️ کاربر کامل حذف شود؟",
                                Some(ik(vec![
                                    vec![b("🗑 بله", &format!("u:dly:{}", id))],
                                    vec![b("⬅️ پنل مدیریت", "adm")],
                                ])),
                            )
                            .await
                    }
                    "dly" => {
                        if let Err(e) = crate::api::delete_user(&self.app, id) {
                            eprintln!("bot: user {} not removed: {}", id, e);
                            return self
                                .edit(chat, mid, "⚠️ حذف نشد؛ دوباره امتحان کنید.", back)
                                .await;
                        }
                        let a = self.app.clone();
                        tokio::spawn(async move { sync::sync_all(&a).await });
                        return self.edit(chat, mid, "🗑 حذف شد.", back).await;
                    }
                    // «inf» (and an unknown action) only shows the account: nothing changed, nothing to apply
                    _ => Ok(()),
                };
                if matches!(act, "rst" | "tgl" | "rgn") {
                    let a = self.app.clone();
                    tokio::spawn(async move { sync::sync_all(&a).await });
                }
                let txt = match (r, db.user(id)) {
                    (Ok(_), Some(u)) => format!("✅\n\n{}", self.account_text(&u)),
                    (Err(e), _) => format!("⚠️ {}", esc(&e)),
                    _ => "پیدا نشد".into(),
                };
                self.edit(chat, mid, &txt, Some(self.user_kb(id))).await;
            }
            _ => {}
        }
    }

    async fn admin_input(&self, uid: i64, chat: i64, w: Wait, text: &str, m: &Value) {
        let db = self.db();
        let kb = Some(self.adm_kb());
        let parts: Vec<&str> = text.split_whitespace().collect();
        match w {
            Wait::Set(k) if !bot_key(&k) => {}
            Wait::Set(k) => {
                // premium emoji: kept in message texts (<tg-emoji>); on a button the first one becomes its emoji
                let kept;
                let v = if is_text_key(&k) {
                    kept = crate::buttons::keep_custom_emoji(text, m);
                    kept.trim()
                } else {
                    text.trim()
                };
                let mut btn_icon = None;
                let cut;
                let v = match (k.strip_prefix("btn_"), crate::buttons::first_custom(m)) {
                    (Some(_), Some((id, off, len))) => {
                        let u: Vec<u16> = text.encode_utf16().collect();
                        cut = if off + len <= u.len() {
                            format!(
                                "{}{}",
                                String::from_utf16_lossy(&u[..off]),
                                String::from_utf16_lossy(&u[off + len..])
                            )
                        } else {
                            text.to_string()
                        };
                        btn_icon = Some(id);
                        cut.trim()
                    }
                    _ => v,
                };
                let retry = |to: String| {
                    Some(ik(vec![
                        vec![b("✏️ دوباره", &format!("set:{}", k))],
                        vec![b("⬅️ بازگشت", &to)],
                    ]))
                };
                let to = match k.strip_prefix("btn_") {
                    Some(x) => format!("bv:{}", x),
                    None if is_text_key(&k) => format!("tv:{}", k),
                    None => back_view(&k).to_string(),
                };
                if v.is_empty() {
                    self.send(chat, "⚠️ لطفاً یک متن بفرستید.", retry(to)).await;
                    return;
                }
                if k.starts_with("btn_") && v.chars().count() > 60 {
                    self.send(chat, "⚠️ متن دکمه حداکثر 60 حرف باشد.", retry(to))
                        .await;
                    return;
                }
                // messages are sent as HTML: make sure Telegram accepts this one before saving it
                if is_text_key(&k)
                    && self
                        .send(chat, &format!("👁 پیش‌نمایش:\n\n{}", v), None)
                        .await
                        .is_none()
                {
                    self.send(chat, "⚠️ تلگرام این متن را قبول نکرد (احتمالاً علامت &lt; یا &gt; یا تگ ناقص دارد). ذخیره نشد.", retry(to)).await;
                    return;
                }
                if k == "ton_address" && crate::pay::raw_address(v).is_none() {
                    self.send(chat, "⚠️ <b>این آدرس TON درست نیست</b>\n\n▫️ با UQ یا EQ شروع می‌شود و 48 حرف است.", retry(to)).await;
                    return;
                }
                // numbers of the referral and offer settings: whole numbers in range (Persian digits too)
                let digits: String = v
                    .chars()
                    .map(|c| match c {
                        '۰'..='۹' => char::from(b'0' + (c as u32 - '۰' as u32) as u8),
                        _ => c,
                    })
                    .collect();
                let num_max = match k.as_str() {
                    "ref_pct" | "renew_bonus_pct" => 100,
                    "ref_new_pct" | "trial_offer_pct" | "back_pct" => 90,
                    "ref_days" => 365,
                    "ref_gb" => 1000,
                    "trial_mb" | "app_trial_mb" => 10240,
                    "trial_hours" | "app_trial_hours" | "trial_offer_hours" | "back_hours" => 720,
                    "app_offer_pct" => 50,
                    "app_offer_hours" => 168,
                    _ => -1,
                };
                let v = if num_max >= 0 {
                    match digits.trim().parse::<f64>() {
                        // a whole number is stored as one («10», never «10.0» or «1e1»)
                        Ok(x) if x >= 0.0 && x <= num_max as f64 && k.ends_with("_gb") => {
                            x.to_string()
                        }
                        Ok(x) if x >= 0.0 && x <= num_max as f64 && x.fract() == 0.0 => {
                            (x as i64).to_string()
                        }
                        _ => {
                            self.send(
                                chat,
                                &format!("⚠️ یک عدد بین 0 و {} بفرستید.", num_max),
                                retry(to),
                            )
                            .await;
                            return;
                        }
                    }
                } else {
                    v.to_string()
                };
                let v = v.as_str();
                if k == "star_usd"
                    && !v
                        .parse::<f64>()
                        .map(|x| x > 0.0005 && x < 1.0)
                        .unwrap_or(false)
                {
                    self.send(chat, "⚠️ یک عدد مثل 0.013 بفرستید.", retry(to))
                        .await;
                    return;
                }
                // every other setting passes the panel's own checks for that key (a URL, an address, a range)
                let v = if is_text_key(&k) || k.starts_with("btn_") {
                    v.to_string()
                } else {
                    match crate::api::setting_value(&k, &Value::String(v.to_string()), v) {
                        Ok(x) => x,
                        Err(e) => {
                            self.send(chat, &format!("⚠️ ذخیره نشد: {}", esc(&e)), retry(to))
                                .await;
                            return;
                        }
                    }
                };
                db.set(&k, &v);
                self.send(chat, "✅ ذخیره شد", None).await;
                if let (Some(x), Some(id)) = (k.strip_prefix("btn_"), btn_icon) {
                    self.try_icon(chat, x, &id).await;
                }
                if let Some(x) = k.strip_prefix("btn_") {
                    self.btn_view(chat, 0, x).await;
                } else if is_text_key(&k) {
                    self.txt_view(chat, 0, &k).await;
                } else {
                    self.admin_view(uid, chat, 0, back_view(&k)).await;
                }
            }
            Wait::AppFile(step) => {
                let Some((abi, _, ends)) = APP_STEPS.get(step) else {
                    return;
                };
                let doc = &m["document"];
                let id = doc["file_id"].as_str().unwrap_or("");
                let name = doc["file_name"].as_str().unwrap_or("").to_string();
                // a name without a dot has no ending (never the whole name taken as one)
                let ext = name
                    .rsplit_once('.')
                    .map(|x| x.1)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if id.is_empty() || !ends.contains(&ext.as_str()) {
                    self.waits
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(uid, Wait::AppFile(step));
                    self.edit_ok(
                        chat,
                        0,
                        &format!(
                            "⚠️ این فایل نیست. {}\n\n{}",
                            ends.iter()
                                .map(|e| format!(".{}", e))
                                .collect::<Vec<_>>()
                                .join(" / "),
                            app_step_text(step)
                        ),
                        Some(app_step_kb()),
                    )
                    .await;
                    return;
                }
                // an Android file named for the other phone type is probably the wrong one: say so, keep it anyway
                let other = *abi != "windows"
                    && crate::apps::abi_of(&name)
                        .map(|a| a != *abi)
                        .unwrap_or(false);
                match crate::apps::put_tg(
                    &self.app,
                    abi,
                    id,
                    &name,
                    doc["file_size"].as_u64().unwrap_or(0),
                ) {
                    Ok(f) => {
                        let note = format!(
                            "✅ <b>{}</b> ذخیره شد{}{}",
                            esc(&f.label()),
                            if f.version.is_empty() {
                                String::new()
                            } else {
                                format!(" (نسخه‌ی {})", esc(&f.version))
                            },
                            if other {
                                "\n⚠️ اسم فایل نوع دیگری را نشان می‌دهد؛ اگر اشتباه است دوباره بفرستید."
                            } else {
                                ""
                            }
                        );
                        if step + 1 < APP_STEPS.len() {
                            self.waits
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .insert(uid, Wait::AppFile(step + 1));
                            self.edit_ok(
                                chat,
                                0,
                                &format!("{}\n\n{}", note, app_step_text(step + 1)),
                                Some(app_step_kb()),
                            )
                            .await;
                        } else {
                            let (t, kb) = self.apps_view();
                            self.edit_ok(chat, 0, &format!("{}\n\n{}", note, t), Some(kb))
                                .await;
                        }
                    }
                    Err(e) => {
                        self.send(chat, &format!("⚠️ {}", esc(&e)), None).await;
                    }
                }
            }
            Wait::Icon(k) => match crate::buttons::first_custom(m) {
                Some((id, _, _)) => {
                    self.try_icon(chat, &k, &id).await;
                    self.btn_view(chat, 0, &k).await;
                }
                None => {
                    self.waits
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(uid, Wait::Icon(k.clone()));
                    self.send(chat, "⚠️ این ایموجی پریمیوم نیست. از پنل ایموجی تلگرام یک ایموجی از پک‌های پریمیوم (با علامت ⭐️) بفرستید.",
                            Some(ik(vec![vec![b("⬅️ انصراف", &format!("bv:{}", k))]]))).await;
                }
            },
            Wait::Plan => {
                let f: Vec<&str> = text.split('|').map(|x| x.trim()).collect();
                if f.len() < 6 {
                    self.send(chat, "⚠️ فرمت نادرست است.", kb).await;
                    return;
                }
                // the same checks as the panel's plan form (crate::api::new_plan): every number present and in range
                let body = json!({"name": f[0], "days": f[1], "gb": f[2], "toman": f[3], "usd": f[4], "conns": f[5], "category": f.get(6).copied().unwrap_or("")});
                let added = crate::api::new_plan(&body)
                    .and_then(|np| db.immediate(|c| crate::api::insert_plan(c, &np)));
                match added {
                    Ok(_) => self.send(chat, "✅ پلن اضافه شد", None).await,
                    Err(e) => {
                        self.send(chat, &format!("⚠️ پلن اضافه نشد: {}", esc(&e)), kb)
                            .await;
                        return;
                    }
                };
                self.admin_view(uid, chat, 0, "a:plans").await;
            }
            Wait::PlanField(id, f) => {
                let v = text.trim();
                let again = Some(ik(vec![
                    vec![b("✏️ دوباره", &format!("pe:{}:{}", id, f))],
                    vec![b("⬅️ پلن", &format!("pv:{}", id))],
                ]));
                // a listed plan only (a custom purchase or an upgrade invoice, active 2, keeps what was sold)
                let r = plan_field(&f, v).and_then(|(col, val)| {
                    db.exec(
                        &format!(
                            "UPDATE plans SET {}=?1 WHERE id=?2 AND COALESCE(active,1) IN (0,1)",
                            col
                        ),
                        &[&val, &id],
                    )
                    .and_then(|n| {
                        if n == 1 {
                            Ok(())
                        } else {
                            Err("not a listed plan".into())
                        }
                    })
                });
                if let Err(e) = r {
                    self.send(chat, &format!("⚠️ مقدار نادرست است: {}", esc(&e)), again)
                        .await;
                    return;
                }
                self.send(chat, "✅ ذخیره شد", None).await;
                self.plan_view(chat, 0, id).await;
            }
            Wait::CatRename(old) => {
                let v = text.trim();
                if v.is_empty() || v == "-" || v.chars().count() > 40 {
                    self.send(
                        chat,
                        "⚠️ اسم دسته خالی نباشد و حداکثر 40 حرف باشد.",
                        Some(ik(vec![vec![b("⬅️ دسته‌بندی‌ها", "a:cats")]])),
                    )
                    .await;
                    return;
                }
                let renamed = db.exec(
                    "UPDATE plans SET category=?1 WHERE category=?2",
                    &[&v, &old],
                );
                if let Err(e) = renamed {
                    self.send(
                        chat,
                        &format!("⚠️ اسم دسته عوض نشد: <code>{}</code>", esc(&e)),
                        Some(ik(vec![vec![b("⬅️ دسته‌بندی‌ها", "a:cats")]])),
                    )
                    .await;
                    return;
                }
                self.send(chat, "✅ اسم دسته عوض شد", None).await;
                self.admin_view(uid, chat, 0, "a:cats").await;
            }
            Wait::GuideNew | Wait::GuideFile(_) => {
                let Some((kind, file)) = media_of(m) else {
                    self.send(
                        chat,
                        "⚠️ ویدیو، گیف، فایل، عکس یا متن بفرستید.",
                        Some(ik(vec![vec![b("⬅️ آموزش‌ها", "a:guides")]])),
                    )
                    .await;
                    return;
                };
                // the caption under the video (or the text itself, for a text tutorial)
                let cap = m["caption"]
                    .as_str()
                    .or_else(|| m["text"].as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let id = self.edit_guides(|g| if let Wait::GuideFile(id) = w {
                    for x in g.iter_mut() {
                        if x["id"].as_i64() == Some(id) {
                            x["kind"] = json!(kind);
                            x["file"] = json!(file);
                            if !cap.is_empty() { x["caption"] = json!(cap); }
                        }
                    }
                    id
                } else {
                    let id = g.iter().filter_map(|x| x["id"].as_i64()).max().unwrap_or(0) + 1;
                    let first: String = cap.lines().next().unwrap_or("").trim().chars().take(40).collect();
                    let title = if !first.is_empty() { first } else if g.is_empty() { "آموزش اتصال".to_string() } else { format!("آموزش {}", g.len() + 1) };
                    g.push(json!({"id": id, "title": title, "kind": kind, "file": file, "caption": cap}));
                    id
                });
                self.send(
                    chat,
                    "✅ <b>آموزش ذخیره شد</b>\n\n▫️ دکمه‌اش برای کاربرها روشن است.",
                    None,
                )
                .await;
                self.guide_view(chat, 0, id).await;
            }
            Wait::GuideTitle(id) => {
                let v: String = text.trim().chars().take(40).collect();
                if v.is_empty() {
                    self.send(
                        chat,
                        "⚠️ عنوان خالی نباشد.",
                        Some(ik(vec![vec![b("⬅️ آموزش", &format!("gv:{}", id))]])),
                    )
                    .await;
                    return;
                }
                self.guide_set(id, "title", json!(v));
                self.guide_view(chat, 0, id).await;
            }
            Wait::GuideCap(id) => {
                let v = text.trim();
                let v = if v == "-" || v == "—" { "" } else { v };
                self.guide_set(id, "caption", json!(v));
                self.guide_view(chat, 0, id).await;
            }
            Wait::Search => {
                let q = text.to_lowercase();
                let res: Vec<User> = db
                    .users()
                    .into_iter()
                    .filter(|u| {
                        u.username.to_lowercase().contains(&q)
                            || u.id.to_string() == q
                            || u.tg_id.to_string() == q
                    })
                    .take(20)
                    .collect();
                if res.is_empty() {
                    self.send(chat, "کاربری پیدا نشد.", kb).await;
                    return;
                }
                let mut rows: Kb = res
                    .iter()
                    .map(|u| {
                        vec![b(
                            &format!(
                                "{} {} · #{}",
                                if u.active() { "🟢" } else { "🔴" },
                                u.username,
                                u.id
                            ),
                            &format!("u:inf:{}", u.id),
                        )]
                    })
                    .collect();
                rows.push(vec![b("⬅️ پنل مدیریت", "adm")]);
                self.send(chat, "نتایج:", Some(ik(rows))).await;
            }
            Wait::Make => {
                if parts.len() < 2 {
                    self.send(chat, "⚠️ فرمت نادرست است.", kb).await;
                    return;
                }
                let (gb, days, conns) = match (
                    bounded(parts[0], 0.0, MAX_PLAN_GB),
                    bounded(parts[1], 0.0, MAX_PLAN_DAYS),
                    parts.get(2).map_or(Some(1.0), |x| bounded(x, 1.0, 100.0)),
                ) {
                    (Some(g), Some(d), Some(c)) => (g, d as i64, c as i64),
                    _ => {
                        self.send(
                            chat,
                            "⚠️ حجم 0 تا 100000 گیگ، روز 0 تا 36500 و کاربر 1 تا 100 باشد.",
                            kb,
                        )
                        .await;
                        return;
                    }
                };
                let name = parts
                    .get(3)
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "auto".to_string());
                if name != "auto" && !valid_cfg_name(&name) {
                    self.send(
                        chat,
                        "⚠️ نام فقط حروف انگلیسی و عدد، 3 تا 12 حرف و اولش حرف (مثل mahtab87).",
                        kb,
                    )
                    .await;
                    return;
                }
                match db.create_user(
                    &name,
                    gb,
                    days,
                    conns,
                    &db.service_protocols("vip"),
                    "",
                    "admin",
                    0,
                ) {
                    Ok(u) => {
                        let a = self.app.clone();
                        tokio::spawn(async move { sync::sync_all(&a).await });
                        self.send(
                            chat,
                            &format!("✅ ساخته شد\n\n{}", self.account_text(&u)),
                            Some(self.user_kb(u.id)),
                        )
                        .await;
                    }
                    Err(e) => {
                        self.send(chat, &format!("⚠️ {}", esc(&e)), kb).await;
                    }
                }
            }
            Wait::Extend(id) => {
                let (days, gb) = match (
                    parts.first().and_then(|x| bounded(x, 0.0, MAX_PLAN_DAYS)),
                    parts
                        .get(1)
                        .map_or(Some(0.0), |x| bounded(x, 0.0, MAX_PLAN_GB)),
                ) {
                    (Some(d), Some(g)) if d >= 1.0 || g > 0.0 => (d as i64, g),
                    _ => {
                        self.send(chat, "⚠️ روز (0 تا 36500) و حجم (0 تا 100000 گیگ) بفرستید؛ دست‌کم یکی بیشتر از صفر.", kb).await;
                        return;
                    }
                };
                match db.extend(id, days, gb).map(|_| db.promote_trial(id)) {
                    Ok(_) => {
                        let a = self.app.clone();
                        tokio::spawn(async move { sync::sync_all(&a).await });
                        let t = db
                            .user(id)
                            .map(|u| self.account_text(&u))
                            .unwrap_or_default();
                        self.send(
                            chat,
                            &format!("✅ تمدید شد\n\n{}", t),
                            Some(self.user_kb(id)),
                        )
                        .await;
                    }
                    Err(e) => {
                        self.send(chat, &format!("⚠️ {}", esc(&e)), kb).await;
                    }
                }
            }
            Wait::Camp(kind) => self.camp_typed(uid, chat, &kind, text).await,
            Wait::Gift(target) => {
                let (days, gb, why) = match parse_gift(text) {
                    Ok(g) => g,
                    Err(e) => {
                        self.waits
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(uid, Wait::Gift(target));
                        let to = if target == 0 {
                            "a:gift".to_string()
                        } else {
                            format!("u:inf:{}", target)
                        };
                        self.send(chat, &e, Some(ik(vec![vec![b("⬅️ انصراف", &to)]])))
                            .await;
                        return;
                    }
                };
                if target == 0 {
                    let targets = self.gift_targets(days, gb);
                    if targets.is_empty() {
                        self.send(
                            chat,
                            "کاربری نیست که این هدیه به او برسد (یا همه نامحدودند).",
                            Some(ik(vec![vec![b("⬅️ هدیه", "a:gift")]])),
                        )
                        .await;
                        return;
                    }
                    let mut tgs: Vec<i64> =
                        targets.iter().map(|u| u.tg_id).filter(|t| *t > 0).collect();
                    tgs.sort_unstable();
                    tgs.dedup();
                    self.gifts
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(uid, (days, gb, why.clone()));
                    let note = if why.is_empty() {
                        String::new()
                    } else {
                        format!("\n📝 {}", esc(&why))
                    };
                    self.send(chat, &format!("🎁 <b>هدیه به همه</b>\n\n{}{}\n\n👥 سرویس‌ها: <b>{}</b>\n✉️ پیام در تلگرام: <b>{}</b> نفر\n\nداده شود؟", gift_text(days, gb), note, targets.len(), tgs.len()),
                        Some(ik(vec![vec![b("✅ بله، هدیه بده", "gfy")], vec![b("⬅️ انصراف", "a:gift")]]))).await;
                    return;
                }
                let Some(u) = db.user(target) else {
                    self.send(chat, "پیدا نشد", kb).await;
                    return;
                };
                let (n, sent) = self
                    .give_gift(std::slice::from_ref(&u), days, gb, &why)
                    .await;
                let t = db
                    .user(target)
                    .map(|u| self.account_text(&u))
                    .unwrap_or_default();
                let head = match (n, sent) {
                    (0, _) => "ℹ️ چیزی عوض نشد (زمان و حجم این کاربر نامحدود است).".to_string(),
                    (_, 0) => format!(
                        "✅ هدیه داده شد ({})\nاین کاربر در ربات نیست، پیامی نرفت.",
                        gift_text(days, gb)
                    ),
                    _ => format!(
                        "✅ هدیه داده شد ({})\n✉️ پیام برای کاربر رفت.",
                        gift_text(days, gb)
                    ),
                };
                self.send(
                    chat,
                    &format!("{}\n\n{}", head, t),
                    Some(self.user_kb(target)),
                )
                .await;
            }
            Wait::DiscountAdd => {
                let (code, pct, uses) = match parse_discount(&parts) {
                    Ok(x) => x,
                    Err(e) => {
                        self.send(chat, &format!("⚠️ {}", e), kb).await;
                        return;
                    }
                };
                let r = db.exec(
                    "INSERT OR REPLACE INTO discounts(code,percent,uses_left,per_user) VALUES(?1,?2,?3,1)",
                    &[&code, &pct, &uses],
                );
                let msg = match r {
                    Ok(_) => "✅ کد تخفیف ساخته شد (هر نفر یک بار)".to_string(),
                    Err(e) => format!("⚠️ کد ساخته نشد: {}", esc(&e)),
                };
                self.send(chat, &msg, kb).await;
            }
            Wait::Broadcast => {
                let (from, msg_id) = (
                    m["chat"]["id"].as_i64().unwrap_or(chat),
                    m["message_id"].as_i64().unwrap_or(0),
                );
                let ok = self.broadcast(from, msg_id, false).await;
                self.send(chat, &format!("{} برای {} کاربر ارسال شد.", "📣", ok), kb)
                    .await;
            }
            Wait::BroadcastPin => {
                let (from, msg_id) = (
                    m["chat"]["id"].as_i64().unwrap_or(chat),
                    m["message_id"].as_i64().unwrap_or(0),
                );
                let ok = self.broadcast(from, msg_id, true).await;
                self.send(chat, &format!("{} برای {} کاربر ارسال شد.", "📌", ok), kb)
                    .await;
            }
            _ => {}
        }
    }

    // ============================================================ هدیه (جبران قطعی)
    /// Accounts a gift for everyone reaches: on, not a trial, not expired, and with a limited time
    /// (for days) or a limited volume (for GB), since unlimited stays unlimited.
    pub(crate) fn gift_targets(&self, days: i64, gb: f64) -> Vec<User> {
        self.db()
            .users()
            .into_iter()
            .filter(|u| u.enabled && u.notes != "trial" && !u.expired())
            .filter(|u| (days > 0 && u.expires_at > 0) || (gb > 0.0 && u.limit_gb > 0.0))
            .collect()
    }

    /// Adds the gift to these accounts and tells each Telegram user once (all their accounts in one
    /// message). Returns (accounts changed, people told).
    pub(crate) async fn give_gift(
        &self,
        users: &[User],
        days: i64,
        gb: f64,
        why: &str,
    ) -> (usize, usize) {
        let db = self.db();
        let mut by_tg: Vec<(i64, Vec<i64>)> = vec![];
        let mut n = 0;
        for u in users {
            if !matches!(db.gift(u.id, days, gb), Ok(true)) {
                continue;
            }
            n += 1;
            if u.tg_id > 0 {
                match by_tg.iter_mut().find(|x| x.0 == u.tg_id) {
                    Some(x) => x.1.push(u.id),
                    None => by_tg.push((u.tg_id, vec![u.id])),
                }
            }
        }
        if n > 0 {
            let a = self.app.clone();
            tokio::spawn(async move { sync::sync_all(&a).await });
        }
        let note = if why.is_empty() {
            String::new()
        } else {
            format!("📝 {}", esc(why))
        };
        let kb = Some(ik(vec![vec![b(&self.bt("my"), "my")]]));
        let mut sent = 0;
        for (i, (tg, ids)) in by_tg.iter().enumerate() {
            let accs: Vec<String> = ids
                .iter()
                .filter_map(|id| db.user(*id))
                .map(|u| self.left_facts(&u))
                .collect();
            let msg = [
                self.tx("txt_gift"),
                format!("🎁 هدیه: <b>{}</b>", gift_text(days, gb)),
                note.clone(),
                accs.join("\n\n"),
            ]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
            if self.send(*tg, &msg, kb.clone()).await.is_some() {
                sent += 1;
            }
            // Telegram allows about 30 messages a second
            if i + 1 < by_tg.len() {
                tokio::time::sleep(std::time::Duration::from_millis(60)).await;
            }
        }
        (n, sent)
    }

    /// What is left of one account, for a gift or a reminder
    pub(crate) fn left_facts(&self, u: &User) -> String {
        let left = if u.limit_gb > 0.0 {
            gb_fa((u.limit_gb - u.used_gb()).max(0.0))
        } else {
            "نامحدود".into()
        };
        [
            fact("اشتراک", &esc(&u.username)),
            fact("حجم باقی‌مانده", &left),
            fact("زمان باقی‌مانده", &fa_digits(&left_text(u))),
        ]
        .join("\n")
    }

    /// A campaign's message to one customer: with the button to their services (a gift they got) or to the shop
    pub(crate) async fn campaign_note(&self, tg: i64, text: &str, gift: bool) {
        let kb = if gift {
            ik(vec![vec![b(&self.bt("my"), "my")]])
        } else {
            ik(vec![vec![
                b(&self.bt("buy"), "buy"),
                b(&self.bt("renew"), "renew"),
            ]])
        };
        let body = json!({"chat_id": tg, "text": text, "parse_mode": "HTML", "disable_web_page_preview": true, "reply_markup": kb});
        if let Err(e) = self.call_res("sendMessage", body).await {
            if gone_chat(&e) {
                self.note_write(
                    "a gone chat not marked",
                    "UPDATE bot_users SET blocked=1 WHERE tg_id=?1",
                    &[&tg],
                );
            }
        }
    }

    // ============================================================ کارهای زمان‌بندی‌شده

    /// Marks unpaid gateway orders that were left too long as expired; returns how many
    fn expire_waiting(&self, t: i64) -> usize {
        self.db().exec(
            "UPDATE orders SET status='expired' WHERE status='waiting' AND ((method='np' AND created<?1) OR (method<>'np' AND created<?2))",
            &[&(t - 2 * 86400), &(t - 86400)]).unwrap_or(0)
    }

    /// Drops started purchases nobody touched for a day
    fn prune_pend(&self, t: i64) {
        self.pend
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, p| t - p.at < PEND_TTL);
    }

    /// Free trials that are over are deleted (their number goes to the next new customer). The owner already got
    /// the offer when the trial ran out or near its end (`trial_hook`); one who did not gets it now.
    async fn clean_trials(&self) {
        let done = self.db().finished_trials();
        for u in &done {
            if let Err(e) = crate::api::delete_user(&self.app, u.id) {
                eprintln!("bot: finished trial {} not removed: {}", u.id, e);
                continue;
            }
            if u.tg_id != 0 && u.warned & 16 == 0 {
                self.trial_offer_msg(u.tg_id, true).await;
            }
        }
        if !done.is_empty() {
            sync::sync_all(&self.app).await;
        }
    }

    /// The moment a trial is used up (its volume) or two hours in, whichever comes first: the customer has just
    /// seen the speed, so the first-purchase offer comes now (`trial_offer_pct` for `trial_offer_hours`, code TEST15)
    async fn trial_hook(&self) {
        let t = now();
        for u in self
            .db()
            .users()
            .into_iter()
            .filter(|u| u.notes == "trial" && u.tg_id != 0 && u.warned & 16 == 0)
        {
            let used_up = u.limit_gb > 0.0 && u.used_gb() >= u.limit_gb;
            if !used_up && t - u.created_at < 2 * 3600 && !u.expired() {
                continue;
            }
            // the flag first: a message that cannot be marked as sent would go again every round
            if !self.note_write(
                "the trial offer not marked",
                "UPDATE users SET warned=warned|16 WHERE id=?1",
                &[&u.id],
            ) {
                continue;
            }
            self.trial_offer_msg(u.tg_id, used_up || u.expired()).await;
        }
    }

    /// The trial's offer: the discount (given now when the customer has none), its code and two buttons
    async fn trial_offer_msg(&self, tg: i64, over: bool) {
        let pct = self.num_set("trial_offer_pct", 0, 90);
        let hours = self.num_set("trial_offer_hours", 1, 720);
        self.give_offer(tg, pct, hours * 3600);
        let got = self.offer(tg).0;
        let head = if over {
            "⏳ تست رایگان شما تمام شد"
        } else {
            "⏳ تست رایگان شما رو به پایان است"
        };
        if got <= 0 {
            // already bought: no offer, only the way to the shop
            self.send(
                tg,
                &page(head, &["👇 برای ادامه، یک پلن انتخاب کنید:"]),
                Some(ik(vec![vec![b(&self.bt("buy"), "buy")]])),
            )
            .await;
            return;
        }
        let t = page(
            head,
            &[
                &[
                    fact("تخفیف خرید", &pct_fa(got)),
                    fact("اعتبار", &format!("{} ساعت", hours)),
                    fact("کد", &format!("<code>{}</code>", self.test_code())),
                ]
                .join("\n"),
                "✅ تخفیف خودش حساب می‌شود.",
            ],
        );
        self.send(
            tg,
            &t,
            Some(ik(vec![vec![b(
                &format!("🛒 خرید با {} تخفیف", pct_fa(got)),
                "buy",
            )]])),
        )
        .await;
    }

    /// Keeping customers, once per account and period (`warned` bits; a renewal or a gift clears them):
    /// 2 = the renewal reminder, 48 hours before the end or at 85% of the volume, with `renew_bonus_pct`% extra
    /// volume when renewed now; 4 = the end; 8 = the win-back, 5 days after the end with nothing renewed: the
    /// BACK20 code for `back_hours`.
    async fn retention(&self, t: i64) {
        // offers that ran out (the renewal bonus of an account, a win-back of a customer): their rows go
        if let Err(e) = self.db().exec("DELETE FROM settings WHERE (k LIKE 'rbonus:%' OR k LIKE 'pc_back:%') AND CAST(v AS INTEGER)<?1", &[&t]) {
            eprintln!("bot: old renewal offers not removed: {}", e);
        }
        // an account the admin switched off is not reminded or courted
        let users: Vec<User> = self
            .db()
            .users()
            .into_iter()
            .filter(|u| u.tg_id != 0 && u.notes != "trial" && u.enabled)
            .collect();
        let pace = || tokio::time::sleep(std::time::Duration::from_millis(60));
        for u in &users {
            let mut flag = u.warned;
            // the flag first: a message that cannot be marked as sent would go again every round
            let mark = |flag: i64| {
                self.note_write(
                    "a retention message not marked",
                    "UPDATE users SET warned=?1 WHERE id=?2",
                    &[&flag, &u.id],
                )
            };
            let renew = |id: i64, label: &str| vec![vec![b(label, &format!("rnw:{}", id))]];
            if u.active() {
                let near_end = u.expires_at > 0 && u.expires_at - t < 48 * 3600;
                let near_full = u.limit_gb > 0.0 && u.used_gb() >= u.limit_gb * 0.85;
                if (near_end || near_full) && flag & 2 == 0 {
                    flag |= 2 | 1;
                    if !mark(flag) {
                        continue;
                    }
                    let pct = self.num_set("renew_bonus_pct", 0, 100);
                    // the extra volume waits for a renewal until a day after the end
                    let until = if u.expires_at > 0 {
                        u.expires_at.max(t) + 86400
                    } else {
                        t + 3 * 86400
                    };
                    if pct > 0 {
                        self.db()
                            .set(&format!("rbonus:{}", u.id), &until.to_string());
                    }
                    let gift = if pct > 0 {
                        format!("🎁 هدیه‌ی تمدید تا قبل از پایان: <b>{} حجم</b>", pct_fa(pct))
                    } else {
                        String::new()
                    };
                    let msg = page(
                        "⏳ اشتراک شما رو به پایان است",
                        &[&self.left_facts(u), &gift],
                    );
                    self.send(u.tg_id, &msg, Some(ik(renew(u.id, &self.bt("renew_this")))))
                        .await;
                    pace().await;
                }
                continue;
            }
            if flag & 4 == 0 {
                flag |= 4;
                if mark(flag) {
                    self.send(
                        u.tg_id,
                        &page(
                            "⛔️ اشتراک شما تمام شد",
                            &[
                                &fact("اشتراک", &esc(&u.username)),
                                "👇 برای اتصال دوباره، تمدید کنید:",
                            ],
                        ),
                        Some(ik(renew(u.id, &self.bt("renew_this")))),
                    )
                    .await;
                    pace().await;
                }
                continue;
            }
            // the win-back: ended 5 days ago (not long before: an old account is left alone), nothing renewed,
            // no other working account
            let ended =
                u.expires_at > 0 && t - u.expires_at >= 5 * 86400 && t - u.expires_at < 30 * 86400;
            let others = users
                .iter()
                .any(|x| x.tg_id == u.tg_id && x.id != u.id && x.active());
            if ended && flag & 8 == 0 && !others {
                flag |= 8;
                if !mark(flag) {
                    continue;
                }
                let (pct, hours) = (
                    self.num_set("back_pct", 0, 90),
                    self.num_set("back_hours", 1, 720),
                );
                if pct <= 0 {
                    continue;
                }
                self.db().set(
                    &format!("pc_back:{}", u.tg_id),
                    &(t + hours * 3600).to_string(),
                );
                let msg = page(
                    "💙 دلتنگ شما هستیم",
                    &[&[
                        fact("اشتراک", &esc(&u.username)),
                        fact("تخفیف تمدید", &pct_fa(pct)),
                        fact("اعتبار", &format!("{} ساعت", hours)),
                        fact("کد", &format!("<code>{}</code>", self.back_code())),
                    ]
                    .join("\n")],
                );
                self.send(
                    u.tg_id,
                    &msg,
                    Some(ik(vec![vec![b(
                        &format!("🔄 تمدید با {} تخفیف", pct_fa(pct)),
                        &format!("rbk:{}", u.id),
                    )]])),
                )
                .await;
                pace().await;
            }
        }
    }

    async fn background(self: Arc<Self>) {
        let mut tick: u64 = 0;
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            if crate::migrate::frozen() {
                continue;
            }
            tick += 1;
            // the bot is alive when Telegram accepts its token and the polling is not refused: a long poll
            // that a network on the way cuts while nobody writes must not make it look offline
            if !self.db().on("bot_paused") {
                let refused = {
                    let e = self.db().get("bot_poll_error");
                    e.contains("Conflict")
                        || e.contains("Unauthorized")
                        || e.contains("Not Found")
                        || e.contains("webhook")
                };
                if !refused && self.call_res("getMe", json!({})).await.is_ok() {
                    self.app
                        .bot_alive
                        .store(now(), std::sync::atomic::Ordering::Relaxed);
                }
            }
            // another panel polls this bot (Telegram answered 409): the admins are told, at most every 6 hours
            let conflict: i64 = self.db().get("bot_conflict").parse().unwrap_or(0);
            let told: i64 = self.db().get("bot_conflict_told").parse().unwrap_or(0);
            if now() - conflict < 300 && now() - told > 6 * 3600 {
                self.db().set("bot_conflict_told", &now().to_string());
                self.notify_admins_pub("⚠️ <b>این ربات در جای دیگری هم روشن است</b>\n\n▫️ مثلاً پنل روی سرور قبلی\n▫️ مشتری‌ها دو جواب می‌گیرند\n\n👇 روی سرور قبلی اجرا کنید:\n<code>systemctl disable --now kanki-panel</code>", None).await;
            }
            // پرداخت‌های ارزی خودکار
            let waiting: Vec<i64> = self
                .db()
                .rows(
                    "SELECT id FROM orders WHERE status='waiting' AND method='np' AND created>?1",
                    [now() - 2 * 86400],
                    |r| r.get(0),
                )
                .unwrap_or_else(|e| {
                    eprintln!("bot: waiting crypto orders not read: {}", e);
                    vec![]
                });
            for oid in waiting {
                self.settle_gateway(oid).await;
            }
            // gateway orders never paid: ZarinPal after a day, NOWPayments after the two days it is checked for.
            // A waiting order keeps a finished trial from being cleaned up.
            self.expire_waiting(now());
            self.prune_pend(now());
            self.trial_hook().await;
            self.clean_trials().await;
            crate::campaign::round(&self.app, &self).await;
            // keeping customers (every 5 minutes): one renewal reminder per period, the end, and the win-back
            if tick.is_multiple_of(5) && self.db().on("warn_on") {
                self.retention(now()).await;
            }
        }
    }
}

/// One step of sending the app's files: what to send now
fn app_step_text(step: usize) -> String {
    let (_, what, _) = APP_STEPS[step.min(APP_STEPS.len() - 1)];
    format!("⬆️ <b>قدم {} از {}</b>\n\n▫️ فایل <b>{}</b> را بفرستید.\n▫️ با «رد شدن»، فایل قبلی می‌ماند.", step + 1, APP_STEPS.len(), what)
}

fn app_step_kb() -> Value {
    ik(vec![
        vec![b("⏭ رد شدن", "askip")],
        vec![b("✖️ تمام / انصراف", "a:apps")],
    ])
}

/// "Which app and how": sent before the config files of one protocol (w = WireGuard, a = AmneziaWG, h = Hysteria2)
fn gift_prompt(who: &str) -> String {
    format!("🎁 <b>هدیه برای {}</b>\n\n▫️ قالب: <code>روز گیگ [دلیل]</code>\n▫️ مثال: <code>2 10 جبران قطعی</code>\n▫️ فقط زمان: <code>1 0</code>\n▫️ فقط حجم: <code>0 5</code>\n\n👇 بفرستید:", who)
}

/// "days GB [reason]" (Persian digits too) -> (days, GB, reason)
pub(crate) fn parse_gift(text: &str) -> Result<(i64, f64, String), String> {
    let t: String = text
        .chars()
        .map(|c| match c {
            '۰'..='۹' => char::from(b'0' + (c as u32 - '۰' as u32) as u8),
            '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
            '٫' => '.',
            _ => c,
        })
        .collect();
    let mut it = t.split_whitespace();
    let bad = || "⚠️ فرمت درست: <code>روز گیگ [دلیل]</code> مثلاً <code>2 10</code>".to_string();
    let days: i64 = it.next().and_then(|x| x.parse().ok()).ok_or_else(bad)?;
    let gb: f64 = it.next().and_then(|x| x.parse().ok()).ok_or_else(bad)?;
    if !(0..=365).contains(&days) || !(0.0..=1000.0).contains(&gb) {
        return Err("⚠️ روز بین 0 تا 365 و گیگ بین 0 تا 1000 باشد.".into());
    }
    if days == 0 && gb == 0.0 {
        return Err("⚠️ حداقل یکی از روز یا گیگ بیشتر از صفر باشد.".into());
    }
    let why: String = it.collect::<Vec<_>>().join(" ").chars().take(200).collect();
    Ok((days, gb, why))
}

/// «10 گیگ و 2 روز»
pub(crate) fn gift_text(days: i64, gb: f64) -> String {
    let mut v = vec![];
    if gb > 0.0 {
        v.push(gb_fa(gb));
    }
    if days > 0 {
        v.push(format!("{} روز", days));
    }
    v.join(" و ")
}

/// Every app of the connection guide on every device it is offered on: (app, device), for pinning a tutorial
const HOW_TARGETS: &[(&str, &str)] = &[
    ("k", "a"),
    ("k", "w"),
    ("z", "a"),
    ("z", "i"),
    ("z", "w"),
    ("v", "a"),
    ("v", "i"),
    ("v", "w"),
    ("g", "a"),
    ("g", "i"),
    ("g", "w"),
];

/// An app of the connection guide: (its name on this device, one line about it)
/// The icon of an app in the device menu
fn app_icon(app: &str) -> &'static str {
    match app {
        "k" => "📱",
        "z" => "🛡️",
        "v" => "🚀",
        _ => "🔐",
    }
}

fn how_app_name(app: &str, os: &str) -> &'static str {
    match (app, os) {
        ("k", _) => "اپلیکیشن کانکی",
        ("z", _) => "AmneziaVPN",
        ("v", "i") => "V2Box",
        ("v", "w") => "v2rayN",
        ("v", _) => "v2rayNG",
        _ => "WireGuard",
    }
}

/// "AmneziaVPN · آیفون" for a pin target
fn how_target_title(app: &str, os: &str) -> String {
    format!(
        "{} · {}",
        how_app_name(app, os),
        match os {
            "i" => "آیفون",
            "w" => "ویندوز",
            _ => "اندروید",
        }
    )
}

fn cfg_help(code: &str) -> String {
    match code {
        "w" => "📥 <b>فایل‌های WireGuard</b>\n\n▫️ برنامه: <b>WireGuard</b>\n▫️ در برنامه: <code>➕ › Import from file</code>",
        "a" => "📥 <b>فایل‌های AmneziaWG</b>\n\n▫️ برنامه: <b>AmneziaWG</b> یا <b>AmneziaVPN</b>\n▫️ در برنامه: <code>➕ › Import from file</code>\n⚠️ با برنامه‌ی WireGuard معمولی وصل نمی‌شود",
        _ => "📥 <b>لینک‌های Hysteria2</b>\n\n▫️ برنامه: <b>v2rayNG</b> یا <b>V2Box</b>\n▫️ در برنامه: <code>➕ › Import from clipboard</code>",
    }
    .to_string()
}

/// The plan's dollar price: its own, or the toman price at the admin's rate (Sales › Toman per dollar)
fn plan_usd(db: &crate::db::Db, p: &Plan) -> f64 {
    if p.usd.is_finite() && p.usd > 0.0 {
        return p.usd;
    }
    let rate: f64 = db
        .get("usd_rate")
        .replace([',', '٬'], "")
        .trim()
        .parse()
        .unwrap_or(0.0);
    if rate.is_finite() && rate > 0.0 && p.toman > 0 {
        ((p.toman as f64 / rate) * 100.0).round() / 100.0
    } else {
        0.0
    }
}

/// A wallet address or a payment text the buyer can pay to
fn wallet_has_address(db: &crate::db::Db) -> bool {
    ["ton_address", "usdt_address", "wallet_text"]
        .iter()
        .any(|k| !(*k == "ton_address" && db.on("ton_on")) && !db.get(k).trim().is_empty())
}

/// A send error that means the customer is gone for the bot (blocked it, deleted the account, chat unknown),
/// not a busy moment (429) or a cut connection
fn gone_chat(e: &str) -> bool {
    let e = e.to_lowercase();
    e.starts_with("forbidden")
        || e.contains("bot was blocked")
        || e.contains("chat not found")
        || e.contains("user is deactivated")
}

/// Today's TON price in dollars (None when the markets cannot be read)
async fn ton_usd(app: &crate::App) -> Option<f64> {
    // the same agreed market price the TON orders use (pay.rs), never a second source of its own
    crate::pay::rates(app)
        .await
        .map(|r| r.ton_usd)
        .filter(|x| x.is_finite() && *x > 0.0)
}

#[cfg(test)]
mod flow_tests {
    //! The customer journey against a fake Telegram API: name prompt, trial, end of the trial, number reuse,
    //! purchase over a trial, rename.
    use super::*;
    use std::sync::atomic::AtomicI64;

    /// What Telegram's HTML parser accepts (Bot API «HTML style»): only its tags, properly nested, no entity inside
    /// `<code>` / `<pre>`, no `<pre>` or second quote inside a `<blockquote>`, and every `&` one of its escapes.
    /// Err says what Telegram would answer «400 Bad Request: can't parse entities» to.
    pub(super) fn tg_html_ok(s: &str) -> Result<(), String> {
        const TAGS: &[&str] = &[
            "b",
            "strong",
            "i",
            "em",
            "u",
            "ins",
            "s",
            "strike",
            "del",
            "code",
            "pre",
            "a",
            "blockquote",
            "tg-spoiler",
            "tg-emoji",
        ];
        let mut stack: Vec<String> = vec![];
        let mut rest = s;
        while let Some(i) = rest.find(['<', '&', '>']) {
            let (c, after) = (rest.as_bytes()[i], &rest[i + 1..]);
            if c == b'>' {
                return Err(format!(
                    "a bare '>' at …{}",
                    rest[i..].chars().take(20).collect::<String>()
                ));
            }
            if c == b'&' {
                let ok = ["lt;", "gt;", "amp;", "quot;"]
                    .iter()
                    .any(|e| after.starts_with(e))
                    || after
                        .strip_prefix('#')
                        .and_then(|d| d.split_once(';'))
                        .is_some_and(|(n, _)| {
                            !n.is_empty() && n.chars().all(|x| x.is_ascii_digit())
                        });
                if !ok {
                    return Err(format!(
                        "a bare '&' at …{}",
                        rest[i..].chars().take(20).collect::<String>()
                    ));
                }
                rest = after;
                continue;
            }
            let Some(end) = after.find('>') else {
                return Err("a '<' that never closes".into());
            };
            let tag = &after[..end];
            rest = &after[end + 1..];
            if let Some(name) = tag.strip_prefix('/') {
                match stack.pop() {
                    Some(open) if open == name => continue,
                    other => return Err(format!("</{}> closes {:?}", name, other)),
                }
            }
            let (name, attrs) = tag.split_once(' ').unwrap_or((tag, ""));
            if !TAGS.contains(&name) {
                return Err(format!("<{}> is not a Telegram tag", name));
            }
            match name {
                "blockquote" if !attrs.is_empty() && attrs.trim() != "expandable" => {
                    return Err(format!("<blockquote {}>", attrs))
                }
                "a" if !attrs.starts_with("href=\"") => return Err("<a> without href".into()),
                "tg-emoji" if !attrs.starts_with("emoji-id=\"") => {
                    return Err("<tg-emoji> without emoji-id".into())
                }
                "a" | "tg-emoji" => {}
                _ if !attrs.is_empty() && name != "blockquote" => {
                    return Err(format!("<{}> takes no attributes", name))
                }
                _ => {}
            }
            if stack.iter().any(|t| t == "code" || t == "pre") {
                return Err(format!("<{}> inside <code>/<pre>", name));
            }
            if stack.iter().any(|t| t == "blockquote") && (name == "pre" || name == "blockquote") {
                return Err(format!("<{}> inside <blockquote>", name));
            }
            stack.push(name.to_string());
        }
        if !stack.is_empty() {
            return Err(format!("left open: {:?}", stack));
        }
        Ok(())
    }

    #[test]
    fn the_html_check_refuses_what_telegram_refuses() {
        assert!(
            tg_html_ok("<b>a</b> &amp; <blockquote expandable>x <code>y</code></blockquote>")
                .is_ok()
        );
        for bad in [
            "<blockquote><pre>x</pre></blockquote>",
            "<b>x",
            "<b><i>x</b></i>",
            "a & b",
            "<code><b>x</b></code>",
            "<div>x</div>",
            "<blockquote collapsed>x</blockquote>",
            "<blockquote><blockquote>x</blockquote></blockquote>",
            "1 > 0",
        ] {
            assert!(tg_html_ok(bad).is_err(), "{}", bad);
        }
        // a name or a link with HTML in it is escaped before it is sent
        assert!(tg_html_ok(&format!("<b>{}</b>", esc("<x> & \"y\""))).is_ok());
    }

    #[test]
    fn units_digits_and_isolates() {
        assert_eq!(gb_fa(50.0), "50 گیگ");
        assert_eq!(gb_fa(12.194), "12.19 گیگ");
        assert_eq!(gb_fa(0.0), "0 گیگ");
        assert_eq!(mb(38_200_000), "38.2 مگابایت");
        assert_eq!(fa_digits("V2Ray · 20 گیگ · x86"), "V2Ray · 20 گیگ · x86");
        assert_eq!(fa_price(125000), "125,000 ت");
        assert_eq!(pct_fa(15), "\u{2066}15%\u{2069}");
        assert_eq!(one_icon("🌐 🎛️ ساخت پلن دلخواه"), "🎛️ ساخت پلن دلخواه");
        assert_eq!(one_icon("🌐 💎 فروشگاه ↗"), "💎 فروشگاه");
        assert_eq!(one_icon("🟢 sara · 👑"), "🟢 sara · 👑");
        assert_eq!(one_icon("1️⃣ نصب"), "1️⃣ نصب");
        // a copy button longer than Telegram allows is left out, never cut
        let kb = ik(vec![
            vec![b("📋 کپی", &format!("copy:{}", "x".repeat(COPY_MAX + 1)))],
            vec![b("📋 کپی", "copy:abc")],
        ]);
        assert_eq!(kb["inline_keyboard"].as_array().unwrap().len(), 1);
        assert_eq!(kb["inline_keyboard"][0][0]["copy_text"]["text"], "abc");
        assert!(kb["inline_keyboard"][0][0].get("callback_data").is_none());
    }

    type Log = Arc<Mutex<Vec<(String, Value)>>>;

    async fn fake_telegram() -> (String, Log) {
        let log: Log = Arc::new(Mutex::new(vec![]));
        let l2 = log.clone();
        let router = axum::Router::new().route(
            "/:bot/:method",
            axum::routing::post(
                move |axum::extract::Path((_bot, m)): axum::extract::Path<(String, String)>,
                      body: String| {
                    let l = l2.clone();
                    async move {
                        let mut v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                        // the right-to-left marks (`rtl_lines`) are counted apart, so the texts compare as written
                        for k in ["text", "caption"] {
                            if let Some(t) = v[k].as_str().map(|t| t.to_string()) {
                                v["_rlm"] = json!(t.matches(RLM).count());
                                v[k] = json!(t.replace(RLM, ""));
                            }
                        }
                        let bad_edit =
                            m == "editMessageText" && v["message_id"].as_i64() == Some(0);
                        l.lock().unwrap_or_else(|e| e.into_inner()).push((m, v));
                        // like Telegram: a message that does not exist cannot be edited
                        axum::Json(if bad_edit {
                            json!({"ok": false})
                        } else {
                            json!({"ok": true, "result": {"message_id": 7}})
                        })
                    }
                },
            ),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        (format!("http://{}", addr), log)
    }

    async fn bot() -> (Arc<Bot>, Log) {
        bot_env(&[]).await
    }

    /// `bot` with more settings of kanki.env (DOMAIN …)
    async fn bot_env(extra: &[(&str, &str)]) -> (Arc<Bot>, Log) {
        let dir =
            std::env::temp_dir().join(format!("kanki-bot-test-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open(dir.join("kanki.db").to_str().unwrap());
        db.set("trial_on", "1");
        let mut env = HashMap::from([("DATA_DIR".to_string(), dir.to_string_lossy().to_string())]);
        env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        let app = Arc::new(App {
            db,
            env,
            hy2_allowed: Mutex::new(HashMap::new()),
            limits: Mutex::new(HashMap::new()),
            reported: Mutex::new(HashMap::new()),
            login_fails: Mutex::new(HashMap::new()),
            sync_lock: tokio::sync::Mutex::new(()),
            bot_alive: AtomicI64::new(0),
            http: reqwest::Client::new(),
            http_insecure: reqwest::Client::new(),
            pin_clients: Mutex::new(HashMap::new()),
        });
        let (api, log) = fake_telegram().await;
        let bot = Arc::new(Bot {
            app,
            token: "TEST".into(),
            admins: vec![ADMIN],
            http: reqwest::Client::new(),
            api,
            waits: Mutex::new(HashMap::new()),
            pend: Mutex::new(HashMap::new()),
            answered: Mutex::new(Default::default()),
            gifts: Mutex::new(HashMap::new()),
            camp_notes: Mutex::new(HashMap::new()),
            order_msgs: Mutex::new(HashMap::new()),
            members: Mutex::new(HashMap::new()),
            me_name: Mutex::new(String::new()),
            screens: Mutex::new(HashMap::new()),
        });
        (bot, log)
    }

    const ADMIN: i64 = 9000;

    /// 3.89: «renew» in the Kanki app: `/start rn_<token>` opens on that account's renewal plans (even when the account
    /// is not this Telegram user's own: the token proves the app holds its code), priced with the app trial's offer;
    /// any way of paying the bot has; the approval renews exactly that account, spends the offer, and never changes
    /// its owner. The link works once; the same button without the token renews nothing of someone else's.
    #[tokio::test]
    async fn an_app_renewal_opens_the_accounts_plans_and_renews_it_with_the_offer() {
        let (bot, log) = bot_env(&[("DOMAIN", "panel.example.com")]).await;
        let db = bot.db();
        db.set("card_on", "1");
        db.set("card_number", "6037000011112222");
        db.set("card_holder", "Kanki");
        kanki_plans_once(db);
        let owner = 5555;
        let acc = bot
            .create_account_svc(owner, 10.0, 30, 1, "", 0, "vip")
            .unwrap();
        let exp0 = db.user(acc.id).unwrap().expires_at;
        db.exec("INSERT INTO app_trials(device_hash,user_id,created,expires,ip) VALUES('devhash',0,?1,?2,'x')", &[&now(), &(now() + 3600)]).unwrap();
        let token = "ReNeWtOkEnAbCdEfGhIjKl";
        db.exec("INSERT INTO app_intents(token,plan_id,target,created,exp,pct,offer_dev) VALUES(?1,0,?2,?3,?4,15,'devhash')",
            &[&token, &acc.id, &now(), &(now() + 1800)]).unwrap();
        let buyer = 7301;
        say(
            &bot,
            from(buyer, "Ali", "ali"),
            &format!("/start rn_{}", token),
        )
        .await;
        let want = format!(":{}", acc.id);
        let rpl = buttons(&log, buyer)
            .into_iter()
            .find(|b| b.1.starts_with("rpl:") && b.1.ends_with(&want))
            .map(|b| b.1)
            .unwrap_or_else(|| panic!("no renewal plan: {}", last(&log, buyer)));
        let pid: i64 = rpl.split(':').nth(1).unwrap().parse().unwrap();
        let p = bot.plan_on_sale(pid).unwrap();
        tap(&bot, from(buyer, "Ali", "ali"), &rpl).await;
        let t = last(&log, buyer);
        assert!(
            t.contains(&toman(crate::appapi::discounted(p.toman, 15))),
            "{}",
            t
        );
        assert!(buttons(&log, buyer).iter().any(|b| b.1 == "pay:card"));
        tap(&bot, from(buyer, "Ali", "ali"), "pay:card").await;
        receipt(&bot, from(buyer, "Ali", "ali")).await;
        let (kind, target, src): (String, i64, String) = db.with(|c| {
            c.query_row(
                "SELECT kind, target, src FROM orders WHERE tg_id=?1 ORDER BY id DESC LIMIT 1",
                [buyer],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
        });
        assert_eq!(
            (kind.as_str(), target, src.as_str()),
            ("renew", acc.id, "app")
        );
        assert!(
            last(&log, ADMIN).contains("تخفیف تست اپ 15%"),
            "{}",
            last(&log, ADMIN)
        );
        let oid: i64 = buttons(&log, ADMIN)
            .iter()
            .rev()
            .find(|b| b.1.starts_with("ap:"))
            .unwrap()
            .1[3..]
            .parse()
            .unwrap();
        tap(&bot, from(ADMIN, "Admin", "admin"), &format!("ap:{}", oid)).await;
        let after = db.user(acc.id).unwrap();
        assert!(
            after.expires_at > exp0,
            "renewed: {} → {}",
            exp0,
            after.expires_at
        );
        assert_eq!(after.tg_id, owner, "the owner never changes");
        assert!(
            db.users_of_tg(buyer).is_empty(),
            "no new account for the payer"
        );
        assert_eq!(
            db.count("SELECT offer_used FROM app_trials WHERE device_hash='devhash'"),
            1,
            "the offer is spent"
        );
        // the same link again, or a made-up one: refused
        say(
            &bot,
            from(buyer, "Ali", "ali"),
            &format!("/start rn_{}", token),
        )
        .await;
        assert!(
            last(&log, buyer).contains("این لینک تمدید دیگر معتبر نیست"),
            "{}",
            last(&log, buyer)
        );
        say(
            &bot,
            from(buyer, "Ali", "ali"),
            "/start rn_ZZZZZZZZZZZZZZZZZZZZZZ",
        )
        .await;
        assert!(last(&log, buyer).contains("این لینک تمدید دیگر معتبر نیست"));
        // someone else's account by the button alone (no handover): never a renewal of it
        let other = 7302;
        tap(&bot, from(other, "Reza", "reza"), &rpl).await;
        tap(&bot, from(other, "Reza", "reza"), "pay:card").await;
        receipt(&bot, from(other, "Reza", "reza")).await;
        let t2: i64 = db.with(|c| {
            c.query_row(
                "SELECT target FROM orders WHERE tg_id=?1 ORDER BY id DESC LIMIT 1",
                [other],
                |r| r.get(0),
            )
            .unwrap_or(-1)
        });
        assert_ne!(t2, acc.id);
    }

    /// 3.89: `/start buy` (the app's «buy» with no account) opens the same shop as the «buy» button
    #[tokio::test]
    async fn the_apps_buy_link_opens_the_shop() {
        let (bot, log) = bot().await;
        kanki_plans_once(bot.db());
        tap(&bot, from(7401, "Ali", "ali"), "buy").await;
        let by_button = (
            last(&log, 7401),
            buttons(&log, 7401)
                .into_iter()
                .map(|b| b.1)
                .collect::<Vec<_>>(),
        );
        say(&bot, from(7402, "Ali", "ali"), "/start buy").await;
        let by_link = (
            last(&log, 7402),
            buttons(&log, 7402)
                .into_iter()
                .map(|b| b.1)
                .collect::<Vec<_>>(),
        );
        assert_eq!(by_button, by_link);
        assert!(!by_link.1.is_empty());
    }

    /// 3.85: what an admin sets in the bot is stored the way the panel stores it: a whole number as one, only a main
    /// menu button hidden
    #[tokio::test]
    async fn admin_settings_from_the_bot_are_stored_checked() {
        let (bot, log) = bot().await;
        let db = bot.db();
        let a = || from(ADMIN, "Admin", "admin");
        tap(&bot, a(), "set:ref_pct").await;
        say(&bot, a(), "۱۰.0").await;
        assert_eq!(db.get("ref_pct"), "10");
        tap(&bot, a(), "set:ref_pct").await;
        say(&bot, a(), "1e9").await;
        assert_eq!(db.get("ref_pct"), "10");
        assert!(
            last(&log, ADMIN).contains("یک عدد بین 0 و 100"),
            "{}",
            last(&log, ADMIN)
        );
        tap(&bot, a(), "hd:trial").await;
        assert!(db.on("hide_trial"));
        tap(&bot, a(), "hd:bot_token").await;
        assert_eq!(db.stored("hide_bot_token"), Ok(None));
    }

    /// 3.78: a purchase enables only its tier's cores; a renewal with a higher tier raises the account to it (nothing
    /// taken away), a lower one never lowers it; a trial turned into a purchase takes exactly the plan's tier
    #[tokio::test]
    async fn purchases_follow_the_tier_and_a_higher_renewal_raises_it() {
        use crate::access::Tier;
        let (bot, _log) = bot().await;
        let v = bot
            .create_account_svc(7201, 20.0, 30, 1, "", 0, "basic")
            .unwrap();
        assert_eq!((v.protocols.as_str(), v.tier()), ("xray,hy2", Tier::Basic));
        let g = bot
            .create_account_svc(7202, 20.0, 30, 1, "", 0, "pro")
            .unwrap();
        assert_eq!((g.protocols.as_str(), g.tier()), ("awg,wg", Tier::Pro));
        // the same tier again: an admin's own change of the list stays
        bot.db()
            .exec("UPDATE users SET protocols='xray' WHERE id=?1", &[&v.id])
            .unwrap();
        bot.set_service(v.id, "basic", true).unwrap();
        assert_eq!(bot.db().user(v.id).unwrap().protocols, "xray");
        // 3.82: BASIC renewed with a PRO plan: a strict PRO account (AmneziaWG + WireGuard, no V2Ray)
        bot.set_service(v.id, "pro", true).unwrap();
        let u = bot.db().user(v.id).unwrap();
        assert_eq!(
            (u.protocols.as_str(), u.tier_raw.as_str(), u.strict),
            ("awg,wg", "pro", true)
        );
        // a PRO account renewed with a BASIC plan stays PRO and keeps its list
        bot.set_service(v.id, "basic", true).unwrap();
        let u = bot.db().user(v.id).unwrap();
        assert_eq!((u.protocols.as_str(), u.tier()), ("awg,wg", Tier::Pro));
        // PRO renewed with VIP: vip with every core
        bot.set_service(g.id, "vip", true).unwrap();
        let u = bot.db().user(g.id).unwrap();
        assert_eq!(
            (u.protocols.as_str(), u.tier()),
            ("xray,hy2,awg,wg", Tier::Vip)
        );
        // 3.82: an account from before keeps its list until its renewal, then it is delivered as its strict tier
        let old = bot
            .create_account_svc(7204, 20.0, 30, 1, "", 0, "pro")
            .unwrap();
        bot.db()
            .exec(
                "UPDATE users SET protocols='xray,hy2,awg,wg', strict=0 WHERE id=?1",
                &[&old.id],
            )
            .unwrap();
        let o = bot.db().user(old.id).unwrap();
        assert!(
            !o.strict && o.has_proto("xray") && o.shows_v2() && o.shows_wg() && !o.shows_code()
        );
        bot.set_service(old.id, "pro", true).unwrap();
        let o = bot.db().user(old.id).unwrap();
        assert_eq!(
            (o.protocols.as_str(), o.tier(), o.strict, o.shows_v2()),
            ("awg,wg", Tier::Pro, true, false)
        );
        // a trial (every core) bought as BASIC: only Xray and Hysteria2
        let t = bot
            .create_account_svc(7203, 1.0, 1, 1, "trial", 0, "vip")
            .unwrap();
        bot.set_service(t.id, "basic", false).unwrap();
        let t = bot.db().user(t.id).unwrap();
        assert_eq!((t.protocols.as_str(), t.tier()), ("xray,hy2", Tier::Basic));
        // an account that is gone is an error, not a silent no-op
        assert!(bot.set_service(99_999, "basic", true).is_err());
    }

    /// The buttons of the last message to a chat: (text, callback data or web app url, colour)
    fn buttons(log: &Log, chat: i64) -> Vec<(String, String, String)> {
        let l = log.lock().unwrap_or_else(|e| e.into_inner());
        let Some((_, v)) = l.iter().rev().find(|(m, v)| {
            (m == "sendMessage"
                || m == "editMessageText"
                || m == "sendPhoto"
                || m == "editMessageCaption")
                && v["chat_id"].as_i64() == Some(chat)
        }) else {
            return vec![];
        };
        v["reply_markup"]["inline_keyboard"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .flat_map(|r| r.as_array().cloned().unwrap_or_default())
            .map(|b| {
                (
                    b["text"].as_str().unwrap_or("").to_string(),
                    b["callback_data"]
                        .as_str()
                        .or(b["web_app"]["url"].as_str())
                        .map(|s| s.to_string())
                        .or_else(|| {
                            b["copy_text"]["text"]
                                .as_str()
                                .map(|s| format!("copy:{}", s))
                        })
                        .unwrap_or_default(),
                    b["style"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect()
    }

    /// The rows of the keyboard of the last message to `chat`
    fn last_kb(log: &Log, chat: i64) -> Vec<Vec<Value>> {
        let l = log.lock().unwrap_or_else(|e| e.into_inner());
        let Some((_, v)) = l.iter().rev().find(|(m, v)| {
            (m == "sendMessage"
                || m == "editMessageText"
                || m == "sendPhoto"
                || m == "editMessageCaption")
                && v["chat_id"].as_i64() == Some(chat)
        }) else {
            return vec![];
        };
        v["reply_markup"]["inline_keyboard"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|r| r.as_array().cloned().unwrap_or_default())
            .collect()
    }

    #[tokio::test]
    async fn the_mini_app_asks_a_config_name_and_gives_the_trial_once() {
        let (bot, log) = bot().await;
        let tg = 7101;
        // a customer who never wrote to the bot, with no usable Telegram name
        assert!(bot.needs_name(tg));
        assert!(bot.set_name(tg, "1bad").is_err());
        assert!(bot.set_name(tg, "a").is_err());
        assert_eq!(
            bot.set_name(tg, "Mahtab87").map(|n| n.to_lowercase()),
            Ok("mahtab87".to_string())
        );
        assert!(!bot.needs_name(tg));
        // the trial: delivered in the chat with that name, then closed for that customer
        assert!(bot.trial_open(tg));
        bot.mini_trial(tg).await;
        let acc = bot.db().users_of_tg(tg);
        assert_eq!(acc.len(), 1, "{}", last(&log, tg));
        assert!(
            acc[0].username.to_lowercase().starts_with("mahtab87"),
            "{}",
            acc[0].username
        );
        assert!(!bot.trial_open(tg));
    }

    #[tokio::test]
    async fn a_custom_purchase_from_the_mini_app_is_paid_in_the_chat_and_delivered() {
        let (bot, log) = bot().await;
        let db = bot.db();
        db.set("card_on", "1");
        db.set("card_number", "6037000011112222");
        db.set("sub_base", "https://sub.example.com");
        db.exec("INSERT INTO plans(name,days,gb,toman,usd,conns,active,style) VALUES('Duo',30,50,300000,0,2,1,''),('Red',30,10,90000,0,1,1,'danger')", &[]).unwrap();
        let buyer = 7001;
        bot.touch(buyer, &from(buyer, "Sara", "sara"), 0);
        // the mini app's «continue and pay»: VIP 25 GB, 30 days, one user = (50,000 + 35,000) + 10 %
        let pid = crate::shop::custom_plan(db, "vip", 25, 30, 1).unwrap();
        bot.start_purchase(buyer, pid, 0).await;
        let t = last(&log, buyer);
        let want = toman(crate::shop::pricing(db).price("vip", 25.0, 30, 1, true));
        assert!(
            t.replace(['\u{2066}', '\u{2069}'], "").contains(
                "▫️ سرویس: <b>👑 Kanki VPN</b>\n▫️ حجم: <b>25 گیگ</b>\n▫️ مدت: <b>30 روز</b>\n▫️ کاربر همزمان: <b>1</b>"
            ) && t.contains(&want),
            "{} / {}",
            t,
            want
        );
        let bs = buttons(&log, buyer);
        assert!(
            bs.iter().any(|b| b.1 == "pay:card" && b.2 == "success"),
            "{:?}",
            bs
        );
        // the custom plan is not listed in the bot; the listed ones have their colours, and the custom-volume button opens the mini app
        // (the first «buy» asks the config name: the Telegram name with one tap)
        tap(&bot, from(buyer, "Sara", "sara"), "buy").await;
        tap(&bot, from(buyer, "Sara", "sara"), "cfgsk:buy").await;
        assert!(
            bot.db().with(|c| c
                .query_row(
                    "SELECT cfg_name FROM bot_users WHERE tg_id=?1",
                    [buyer],
                    |r| r.get::<_, String>(0)
                )
                .unwrap())
                == "sara"
        );
        // 3.77: only VIP on sale: straight to its plans, the custom plan and the whole shop in the mini app
        let bs = buttons(&log, buyer);
        assert!(
            bs.iter()
                .any(|b| b.1 == "https://sub.example.com/tg/?buy=1"),
            "{:?}",
            bs
        );
        assert!(!bs.iter().any(|b| b.0.contains("دلخواه VIP")), "{:?}", bs);
        // the plans only on their buttons (never listed in the text), each with its volume, days, users and price
        let t = last(&log, buyer);
        assert!(!t.contains("300,000") && !t.contains("GB"), "{}", t);
        assert!(
            bs.iter().any(
                |b| b.0 == "\u{200F}50 گیگ · 30 روزه · 2 کاربر | 300,000 ت" && b.2 == "success"
            ),
            "{:?}",
            bs
        );
        assert!(
            bs.iter()
                .any(|b| b.0 == "\u{200F}10 گیگ · 30 روزه · 1 کاربر | 90,000 ت" && b.2 == "danger"),
            "{:?}",
            bs
        );
        assert!(
            bs.iter().any(
                |b| b.1 == "https://sub.example.com/tg/?buy=1&shop=vip&tab=custom"
                    && b.2 == "primary"
            ),
            "{:?}",
            bs
        );
        assert!(
            !log.lock()
                .unwrap()
                .iter()
                .any(|(_, v)| v.to_string().contains("\"_k\"")),
            "the colour key is not sent to Telegram"
        );
        // paid by card: the receipt, the admin approves (green / red buttons), the account has the custom volume and days
        bot.start_purchase(buyer, pid, 0).await;
        tap(&bot, from(buyer, "Sara", "sara"), "pay:card").await;
        receipt(&bot, from(buyer, "Sara", "sara")).await;
        let adm = buttons(&log, ADMIN);
        assert!(
            adm.iter()
                .any(|b| b.1.starts_with("ap:") && b.2 == "success")
                && adm
                    .iter()
                    .any(|b| b.1.starts_with("rj:") && b.2 == "danger"),
            "{:?}",
            adm
        );
        let oid: i64 = adm.iter().find(|b| b.1.starts_with("ap:")).unwrap().1[3..]
            .parse()
            .unwrap();
        tap(&bot, from(ADMIN, "Admin", "admin"), &format!("ap:{}", oid)).await;
        let acc = db.users_of_tg(buyer);
        assert_eq!(acc.len(), 1);
        assert_eq!((acc[0].limit_gb, acc[0].max_conn), (25.0, 1));
        assert!(acc[0].expires_at - now() > 29 * 86400);
        // renewing that account with the two-user plan (from the mini app): more volume and two users
        let duo: i64 = db.with(|c| {
            c.query_row("SELECT id FROM plans WHERE name='Duo'", [], |r| r.get(0))
                .unwrap()
        });
        bot.start_purchase(buyer, duo, acc[0].id).await;
        tap(&bot, from(buyer, "Sara", "sara"), "pay:card").await;
        receipt(&bot, from(buyer, "Sara", "sara")).await;
        let oid: i64 = buttons(&log, ADMIN)
            .iter()
            .find(|b| b.1.starts_with("ap:"))
            .unwrap()
            .1[3..]
            .parse()
            .unwrap();
        tap(&bot, from(ADMIN, "Admin", "admin"), &format!("ap:{}", oid)).await;
        let u = db.user(acc[0].id).unwrap();
        assert_eq!(
            (u.limit_gb, u.max_conn, db.users_of_tg(buyer).len()),
            (75.0, 2, 1)
        );
        // someone else's account cannot be the target: it becomes a new account
        bot.start_purchase(4242, duo, acc[0].id).await;
        assert_eq!(
            bot.pend
                .lock()
                .unwrap()
                .get(&4242)
                .map(|p| (p.kind.clone(), p.target)),
            Some(("new".to_string(), 0))
        );
    }

    #[tokio::test]
    async fn two_services_a_v2ray_purchase_and_the_dated_approval() {
        let (bot, log) = bot().await;
        let db = bot.db();
        db.set("card_on", "1");
        db.set("card_number", "6037000011112222");
        db.set("sub_base", "https://sub.example.com");
        db.exec("INSERT INTO plans(name,days,gb,toman,usd,conns,active,service) VALUES('Std',30,30,85000,0,1,1,'basic'),('Pro',30,50,190000,0,1,1,'vip')", &[]).unwrap();
        let buyer = 7101;
        bot.touch(buyer, &from(buyer, "Nima", "nima"), 0);
        db.exec(
            "UPDATE bot_users SET cfg_name='nima' WHERE tg_id=?1",
            &[&buyer],
        )
        .unwrap();
        // "buy" shows the two services first, each with its own plans only
        tap(&bot, from(buyer, "Nima", "nima"), "buy").await;
        let bs = buttons(&log, buyer);
        assert!(
            bs.iter().any(|b| b.1 == "psv:b:v") && bs.iter().any(|b| b.1 == "psv:b:p"),
            "{:?}",
            bs
        );
        assert!(
            bs.iter()
                .any(|b| b.0 == "\u{200F}💠 اشتراک 🔸 \u{2066}V2Ray\u{2069} 🔸 اقتصادی")
                && bs
                    .iter()
                    .any(|b| b.0 == "\u{200F}👑 اپلیکیشن 🔸 \u{2066}Kanki VPN\u{2069} 🔸 اختصاصی"),
            "{:?}",
            bs
        );
        // only the tiers on sale (no PRO plan here); no price in the text or on a tier button
        assert!(
            !bs.iter().any(|b| b.1 == "psv:b:g") && !bs.iter().any(|b| b.0.contains("85,000")),
            "{:?}",
            bs
        );
        assert!(
            !last(&log, buyer).contains("85,000") && !last(&log, buyer).contains("85,000"),
            "{}",
            last(&log, buyer)
        );
        tap(&bot, from(buyer, "Nima", "nima"), "psv:b:v").await;
        let bs = buttons(&log, buyer);
        let std_id: i64 = db.with(|c| {
            c.query_row("SELECT id FROM plans WHERE name='Std'", [], |r| r.get(0))
                .unwrap()
        });
        assert!(
            bs.iter().any(|b| b.1 == format!("pl:{}", std_id))
                && !bs.iter().any(|b| b.0.contains("50GB")),
            "{:?}",
            bs
        );
        assert!(
            bs.iter().any(|b| b.1 == "psv:b"),
            "back goes to the service menu: {:?}",
            bs
        );
        // the v2ray plan, paid by card and approved: an Xray-only account and the v2ray guide
        tap(&bot, from(buyer, "Nima", "nima"), &format!("pl:{}", std_id)).await;
        tap(&bot, from(buyer, "Nima", "nima"), "pay:card").await;
        receipt(&bot, from(buyer, "Nima", "nima")).await;
        let oid: i64 = buttons(&log, ADMIN)
            .iter()
            .find(|b| b.1.starts_with("ap:"))
            .unwrap()
            .1[3..]
            .parse()
            .unwrap();
        tap_id(
            &bot,
            from(ADMIN, "Admin", "admin"),
            &format!("ap:{}", oid),
            "qap",
        )
        .await;
        // the tap is answered with the success text, and the receipt has no buttons and says when it was delivered
        assert_eq!(
            answers(&log, "qap"),
            vec!["✅ سفارش تأیید شد؛ کانفیگ برای مشتری ارسال می‌شود".to_string()]
        );
        // a photo receipt is changed in its caption
        let edits: Vec<Value> = log
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, v)| {
                (m == "editMessageText" || m == "editMessageCaption")
                    && v["chat_id"].as_i64() == Some(ADMIN)
            })
            .map(|x| x.1.clone())
            .collect();
        let fin = edits.last().unwrap();
        let fin_t = fin["text"].as_str().or(fin["caption"].as_str()).unwrap();
        assert!(
            fin_t.contains("تأیید و تحویل شد") && fin_t.contains("ساعت"),
            "{}",
            fin
        );
        assert!(
            fin.get("reply_markup").is_none(),
            "no approve / reject buttons left: {}",
            fin
        );
        // no call carries an empty keyboard
        assert!(!log.lock().unwrap().iter().any(|(_, v)| v
            .get("reply_markup")
            .map(|r| r["inline_keyboard"].is_null()
                && r.get("keyboard").is_none()
                && r.get("remove_keyboard").is_none())
            .unwrap_or(false)));
        // the receipt message itself (message 7) and the tapped copy (message 5) both changed
        assert!(
            edits.iter().any(|e| e["message_id"] == 7)
                && edits.iter().any(|e| e["message_id"] == 5)
        );
        let acc = db.users_of_tg(buyer);
        assert_eq!(acc.len(), 1);
        assert_eq!(
            (acc[0].protocols.as_str(), acc[0].service()),
            ("xray,hy2", "basic")
        );
        let t = last(&log, buyer);
        assert!(
            t.contains("خرید شما انجام شد")
                && t.contains("/sub/h/")
                && t.contains("▫️ پلن: <b>Std</b>"),
            "{}",
            t
        );
        // the link is isolated left to right outside its <code>
        assert!(
            t.contains("\u{2066}<code>") && !t.contains("کد ورود اپلیکیشن"),
            "{}",
            t
        );
        // the short delivery: the one-tap copy of the link, the apps, the tutorial (when there is one) and support
        let full = buttons(&log, buyer);
        assert!(
            full.iter().any(|b| b.0 == "📋 کپی لینک اشتراک"
                && b.1.starts_with("copy:https://")
                && b.1.contains("/sub/h/")),
            "{:?}",
            full
        );
        assert!(
            !full.iter().any(|b| b.0 == "📋 کپی کد ورود"),
            "a v2ray account has no app code to copy: {:?}",
            full
        );
        let bs: Vec<String> = full.into_iter().map(|b| b.0).collect();
        assert!(t.contains("دستگاه خود را انتخاب کنید"), "{}", t);
        assert!(
            ["🤖 اندروید", "🍏 آیفون", "💻 ویندوز"]
                .iter()
                .all(|d| bs.iter().any(|b| b == d))
                && bs.iter().any(|b| b == "💬 پشتیبانی")
                && bs.len() <= 8,
            "{:?}",
            bs
        );
        // the connection guide of a v2ray account on an iPhone: only V2Box, with its subscription link
        tap(
            &bot,
            from(buyer, "Nima", "nima"),
            &format!("hw:{}:i", acc[0].id),
        )
        .await;
        let bs = buttons(&log, buyer);
        assert_eq!(
            bs.iter()
                .filter(|b| b.1.starts_with("hw:") && b.1.matches(':').count() == 3)
                .map(|b| b.0.clone())
                .collect::<Vec<_>>(),
            vec!["🚀 V2Box".to_string()],
            "{:?}",
            bs
        );
        tap(
            &bot,
            from(buyer, "Nima", "nima"),
            &format!("hw:{}:i:v", acc[0].id),
        )
        .await;
        let t = last(&log, buyer);
        assert!(
            t.contains("Add subscription") && t.contains("/sub/h/") && !t.contains("AmneziaVPN"),
            "{}",
            t
        );
        // another account's guide: nothing
        let n = log.lock().unwrap().len();
        tap(&bot, from(4242, "X", "x"), &format!("hw:{}:i:v", acc[0].id)).await;
        assert!(!log.lock().unwrap()[n..]
            .iter()
            .any(|(m, v)| m == "sendMessage"
                && v["chat_id"] == 4242
                && v["text"].as_str().unwrap_or("").contains("/sub/h/")));
        // a second tap on approve: already decided
        tap_id(
            &bot,
            from(ADMIN, "Admin", "admin"),
            &format!("ap:{}", oid),
            "qap2",
        )
        .await;
        assert_eq!(
            answers(&log, "qap2"),
            vec!["این سفارش قبلاً بررسی شده.".to_string()]
        );
        // 3.85: a renewal stays in its tier: the VIP plan is refused for this V2Ray account (that is an upgrade), and
        // its renewal list holds only the V2Ray plans
        let pro: i64 = db.with(|c| {
            c.query_row("SELECT id FROM plans WHERE name='Pro'", [], |r| r.get(0))
                .unwrap()
        });
        let std_id: i64 = db.with(|c| {
            c.query_row("SELECT id FROM plans WHERE name='Std'", [], |r| r.get(0))
                .unwrap()
        });
        let before: i64 = db.with(|c| {
            c.query_row("SELECT COUNT(*) FROM orders", [], |r| r.get(0))
                .unwrap()
        });
        bot.start_purchase(buyer, pro, acc[0].id).await;
        tap(&bot, from(buyer, "Nima", "nima"), "pay:card").await;
        assert!(
            last(&log, buyer).contains("این پلن برای این خرید نیست"),
            "{}",
            last(&log, buyer)
        );
        tap(
            &bot,
            from(buyer, "Nima", "nima"),
            &format!("rpl:{}:{}", pro, acc[0].id),
        )
        .await;
        assert!(
            last(&log, buyer).contains("این پلن برای تمدید نیست"),
            "{}",
            last(&log, buyer)
        );
        assert_eq!(
            db.with(|c| c
                .query_row("SELECT COUNT(*) FROM orders", [], |r| r.get::<_, i64>(0))
                .unwrap()),
            before
        );
        tap(
            &bot,
            from(buyer, "Nima", "nima"),
            &format!("rnw:{}", acc[0].id),
        )
        .await;
        let bs = buttons(&log, buyer);
        assert!(
            bs.iter()
                .any(|b| b.1 == format!("rpl:{}:{}", std_id, acc[0].id))
                && !bs.iter().any(|b| b.1.starts_with(&format!("rpl:{}:", pro))),
            "{:?}",
            bs
        );
        let u = db.user(acc[0].id).unwrap();
        assert_eq!(
            (u.tier(), db.users_of_tg(buyer).len()),
            (crate::access::Tier::Basic, 1)
        );
        // 3.77: with one service on sale, «buy» opens straight on its plans
        db.exec("UPDATE plans SET active=0 WHERE name='Std'", &[])
            .unwrap();
        tap(&bot, from(buyer, "Nima", "nima"), "buy").await;
        let bs = buttons(&log, buyer);
        assert!(
            bs.iter().any(|b| b.1 == format!("pl:{}", pro))
                && !bs.iter().any(|b| b.0.starts_with("⚡")),
            "{:?}",
            bs
        );
        // the admin menu: the gift and the campaigns first, then four groups
        tap(&bot, from(ADMIN, "Admin", "admin"), "adm").await;
        let g: Vec<String> = buttons(&log, ADMIN).into_iter().map(|b| b.1).collect();
        // first the whole management in the admin mini app (3.48), then the four groups
        assert_eq!(g.len(), 7);
        assert!(g[0].ends_with("/tg/?admin=bot"), "{}", g[0]);
        assert_eq!(&g[1..6], &["a:camp", "ag:o", "ag:u", "ag:s", "ag:t"]);
        assert_eq!(g[6], "home");
        // 4.0: the sales bot only sells: no backup, no server or tunnel state, on any of its admin pages, and an old
        // message's button for one does nothing
        for page in ["adm", "ag:o", "ag:u", "ag:s", "ag:t", "a:gen"] {
            tap(&bot, from(ADMIN, "Admin", "admin"), page).await;
            for (text, data, _) in buttons(&log, ADMIN) {
                assert!(
                    !["a:backup", "a:paths", "a:nodes", "tg:backup_on"].contains(&data.as_str())
                        && !text.contains("بکاپ")
                        && !data.contains("admin=paths"),
                    "{}: {} {}",
                    page,
                    text,
                    data
                );
            }
        }
        let docs = |log: &Log| {
            log.lock()
                .unwrap()
                .iter()
                .filter(|(m, _)| m == "sendDocument")
                .count()
        };
        let before = docs(&log);
        for old in ["a:backup", "a:paths", "a:nodes"] {
            tap(&bot, from(ADMIN, "Admin", "admin"), old).await;
        }
        assert_eq!(docs(&log), before);
        tap(&bot, from(ADMIN, "Admin", "admin"), "ag:s").await;
        assert!(buttons(&log, ADMIN).iter().any(|b| b.1 == "a:plans"));
        tap(&bot, from(ADMIN, "Admin", "admin"), "a:plans").await;
        let bs = buttons(&log, ADMIN);
        assert!(
            bs.iter()
                .any(|b| b.0 == "🟢 50 گیگ | یک‌ماهه | 190,000 ت · 👑"),
            "{:?}",
            bs
        );
        // the plan's tier can be switched from its page: VIP -> BASIC -> PRO -> VIP
        let sv = |db: &crate::db::Db| -> String {
            db.with(|c| {
                c.query_row("SELECT service FROM plans WHERE id=?1", [pro], |r| r.get(0))
                    .unwrap()
            })
        };
        tap(&bot, from(ADMIN, "Admin", "admin"), &format!("psw:{}", pro)).await;
        assert_eq!(sv(db), "basic");
        tap(&bot, from(ADMIN, "Admin", "admin"), &format!("psw:{}", pro)).await;
        assert_eq!(sv(db), "pro");
        tap(&bot, from(ADMIN, "Admin", "admin"), &format!("psw:{}", pro)).await;
        assert_eq!(sv(db), "vip");
    }

    /// The bot as a customer and an admin see it: every message and button of the main flows, written to
    /// `TOUR_OUT` (JSON) for a Telegram-like page (`scripts/bot_tour.js`). Run: `TOUR_OUT=/tmp/tour.json cargo test
    /// --release bot_tour -- --ignored`
    #[tokio::test]
    #[ignore]
    async fn bot_tour() {
        let (bot, log) = bot().await;
        let db = bot.db();
        db.set("sub_base", "https://sub.example.com");
        db.set("support", "@kanki_support");
        kanki_plans_once(db);
        ux_once(db);
        let step = |t: &str| {
            log.lock()
                .unwrap()
                .push(("STEP".into(), json!({ "title": t })))
        };
        let c = 7901;
        bot.touch(c, &from(c, "Sara", "sara"), 0);
        step("/start");
        say(&bot, from(c, "Sara", "sara"), "/start").await;
        step("🎁 تست رایگان");
        tap(&bot, from(c, "Sara", "sara"), "trial:v").await;
        tap(&bot, from(c, "Sara", "sara"), "cfgsk:trial").await;
        let tr = db
            .users_of_tg(c)
            .into_iter()
            .find(|u| u.notes == "trial")
            .unwrap();
        step("دو ساعت بعد از تست (قیف خرید)");
        db.exec(
            "UPDATE users SET created_at=?1 WHERE id=?2",
            &[&(now() - 7300), &tr.id],
        )
        .unwrap();
        bot.trial_hook().await;
        step("🛒 خرید اشتراک");
        tap(&bot, from(c, "Sara", "sara"), "buy").await;
        step("👑 همه‌کاره VIP");
        tap(&bot, from(c, "Sara", "sara"), "psv:b:p").await;
        let pid = buttons(&log, c)
            .iter()
            .find(|b| b.1.starts_with("pl:"))
            .map(|b| b.1.clone())
            .unwrap();
        step("یک پلن");
        tap(&bot, from(c, "Sara", "sara"), &pid).await;
        step("کد تخفیف TEST15");
        tap(&bot, from(c, "Sara", "sara"), "disc").await;
        say(&bot, from(c, "Sara", "sara"), "TEST15").await;
        step("تحویل بعد از خرید");
        let u = bot.create_account(c, 50.0, 30, 1, "order #1").unwrap();
        let (t, kb) = bot.delivery(&bot.tx("txt_bought"), &u, "VIP 50 GB");
        bot.send(c, &t, Some(kb)).await;
        for (svc, title) in [("basic", "تحویل V2Ray"), ("pro", "تحویل آمنزیا و وایرگارد")]
        {
            step(title);
            let o = bot.create_account_svc(c, 60.0, 30, 2, "", 0, svc).unwrap();
            let (t, kb) = bot.delivery(&bot.tx("txt_bought"), &o, "");
            bot.send(c, &t, Some(kb)).await;
            step(&format!("{} › راهنمای اندروید", title));
            let app = if svc == "basic" { "v" } else { "z" };
            tap(
                &bot,
                from(c, "Sara", "sara"),
                &format!("hw:{}:a:{}", o.id, app),
            )
            .await;
            step(&format!("{} › صفحه‌ی اشتراک", title));
            tap(&bot, from(c, "Sara", "sara"), &format!("acc:{}", o.id)).await;
        }
        step("راهنمای اتصال › اندروید");
        tap(&bot, from(c, "Sara", "sara"), &format!("hw:{}:a", u.id)).await;
        step("📦 سرویس‌های من");
        tap(&bot, from(c, "Sara", "sara"), "my").await;
        step("یادآوری تمدید (48 ساعت مانده)");
        db.exec(
            "UPDATE users SET expires_at=?1 WHERE id=?2",
            &[&(now() + 40 * 3600), &u.id],
        )
        .unwrap();
        bot.retention(now()).await;
        step("پایان اشتراک");
        db.exec(
            "UPDATE users SET expires_at=?1 WHERE id=?2",
            &[&(now() - 60), &u.id],
        )
        .unwrap();
        bot.retention(now()).await;
        step("5 روز بعد (بازگشت مشتری)");
        db.exec(
            "UPDATE users SET expires_at=?1 WHERE id=?2",
            &[&(now() - 5 * 86400 - 60), &u.id],
        )
        .unwrap();
        bot.retention(now()).await;
        step("🤝 دعوت از دوستان");
        tap(&bot, from(c, "Sara", "sara"), "ref").await;
        step("💬 پشتیبانی");
        tap(&bot, from(c, "Sara", "sara"), "support").await;
        step("ادمین › /start و پنل مدیریت");
        say(&bot, from(ADMIN, "Admin", "admin"), "/start").await;
        tap(&bot, from(ADMIN, "Admin", "admin"), "adm").await;
        for (title, data) in [
            ("ادمین › هدیه و کمپین", "a:camp"),
            ("ادمین › هدیه به همه › مقدار", "cq:g"),
            ("ادمین › هدیه به همه › پیش‌نمایش", "cq:g:5:0"),
            ("ادمین › هدیه به همه › انجام", "cq:g:5:0:go"),
            ("ادمین › تخفیف › پیش‌نمایش", "cq:d:20:1"),
            ("ادمین › پلن‌ها", "a:plans"),
            ("ادمین › تنظیمات عمومی", "a:gen"),
            ("ادمین › آمار", "a:stats"),
        ] {
            step(title);
            tap(&bot, from(ADMIN, "Admin", "admin"), data).await;
        }
        step("ادمین › دعوت و تخفیف‌ها");
        tap(&bot, from(ADMIN, "Admin", "admin"), "a:ref").await;
        let out = std::env::var("TOUR_OUT").unwrap_or_else(|_| "/tmp/bot_tour.json".into());
        let l = log.lock().unwrap().clone();
        let v: Vec<Value> = l
            .into_iter()
            .map(|(m, v)| json!({ "m": m, "v": v }))
            .collect();
        std::fs::write(out, serde_json::to_string(&v).unwrap()).unwrap();
    }

    #[tokio::test]
    async fn the_main_menu_in_its_rows_and_the_short_welcome() {
        let (bot, log) = bot().await;
        let db = bot.db();
        // an older custom welcome and button text give way once to the new layout
        db.set("welcome", "old long welcome");
        db.set("btn_my", "📊 old");
        // so do the colours of the old layout; one the admin picks after that stays
        db.set("bst_miniapp", "danger");
        assert!(ux_once(db));
        assert_eq!(db.get("bst_miniapp"), "");
        db.set("bst_miniapp", "danger");
        assert!(!ux_once(db));
        assert_eq!(db.get("bst_miniapp"), "danger");
        db.set("bst_miniapp", "");
        let c = 7801;
        say(&bot, from(c, "Sara", "sara"), "/start").await;
        let t = last(&log, c);
        assert_eq!(t, "👋 <b>به کانکی وی‌پی‌ان خوش آمدید</b>\n\n▫️ تحویل فوری بعد از پرداخت\n▫️ سرعت بالا و اتصال پایدار\n▫️ پشتیبانی همیشه در دسترس\n\n👇 از منوی زیر انتخاب کنید:");
        assert!(
            !t.chars().any(|c| ('\u{06F0}'..='\u{06F9}').contains(&c)),
            "English digits only: {}",
            t
        );
        for gone in ["Kanki VPN", "قطعی", "آلمان", "پینگ", "لوکیشن"] {
            assert!(!t.contains(gone), "{}: {}", gone, t);
        }
        // the configured brand name takes its place
        db.set("brand_name", "Nova");
        say(&bot, from(c, "Sara", "sara"), "/start").await;
        assert!(
            last(&log, c).starts_with("👋 <b>به Nova خوش آمدید</b>"),
            "{}",
            last(&log, c)
        );
        db.set("brand_name", "");
        let l = log.lock().unwrap().clone();
        let (_, v) = l
            .iter()
            .rev()
            .find(|(m, v)| {
                m == "sendMessage"
                    && v["chat_id"] == c
                    && v["reply_markup"]["inline_keyboard"].is_array()
            })
            .unwrap();
        let rows: Vec<Vec<String>> = v["reply_markup"]["inline_keyboard"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                r.as_array()
                    .unwrap()
                    .iter()
                    .map(|b| b["text"].as_str().unwrap().to_string())
                    .collect()
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                vec!["🛒 خرید اشتراک"],
                vec!["🔄 تمدید اشتراک", "🎁 تست رایگان"],
                vec!["📦 سرویس‌های من", "📱 دانلود اپلیکیشن"],
                vec!["📖 راهنمای اتصال", "🤝 دعوت دوستان"],
                vec!["💬 پشتیبانی"]
            ]
        );
        // 4.2: blocks of one colour from the top (green, blue, red), never a chessboard
        let tones: Vec<Vec<String>> = v["reply_markup"]["inline_keyboard"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                r.as_array()
                    .unwrap()
                    .iter()
                    .map(|b| b["style"].as_str().unwrap_or("").to_string())
                    .collect()
            })
            .collect();
        assert_eq!(
            tones,
            vec![
                vec!["success"],
                vec!["success", "success"],
                vec!["primary", "primary"],
                vec!["primary", "primary"],
                vec!["danger"]
            ]
        );
        // the admin's menu has the management row under them
        say(&bot, from(ADMIN, "Admin", "admin"), "/start").await;
        let l = log.lock().unwrap().clone();
        let (_, v) = l
            .iter()
            .rev()
            .find(|(m, v)| {
                m == "sendMessage"
                    && v["chat_id"] == ADMIN
                    && v["reply_markup"]["inline_keyboard"].is_array()
            })
            .unwrap();
        assert_eq!(
            v["reply_markup"]["inline_keyboard"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()[0]["text"],
            "⚙️ پنل مدیریت"
        );
        // the tutorial with no video yet: the buy and trial buttons (no account) instead of «nothing here»
        tap(&bot, from(c, "Sara", "sara"), "guide").await;
        assert!(
            buttons(&log, c).iter().any(|b| b.1 == "trial"),
            "{:?}",
            buttons(&log, c)
        );
    }

    /// The short trial: 300 MB for 3 hours, one user; its offer comes when the volume is gone or two hours in
    /// (once), the TEST15 code works only for that customer and only until they buy or it ends
    #[tokio::test]
    async fn the_trial_its_offer_and_the_personal_codes() {
        let (bot, log) = bot().await;
        let db = bot.db();
        ux_once(db);
        let c = 7951;
        bot.touch(c, &from(c, "Sara", "sara"), 0);
        db.exec("UPDATE bot_users SET cfg_name='sara' WHERE tg_id=?1", &[&c])
            .unwrap();
        tap(&bot, from(c, "Sara", "sara"), "trial:v").await;
        let tr = db
            .users_of_tg(c)
            .into_iter()
            .find(|u| u.notes == "trial")
            .unwrap();
        assert!(
            (tr.limit_gb * 1024.0 - 500.0).abs() < 1.0 && tr.max_conn == 1,
            "{:?}",
            (tr.limit_gb, tr.max_conn)
        );
        assert!((tr.expires_at - now() - 2 * 3600).abs() < 5);
        assert_eq!(
            (
                tr.protocols.as_str(),
                tr.combo_trial(),
                tr.shows_v2(),
                tr.shows_wg(),
                tr.shows_code()
            ),
            ("xray,hy2,awg,wg", true, true, true, false)
        );
        assert!(
            last(&log, c).contains("500 مگابایت")
                && last(&log, c).contains("2 ساعت")
                && !last(&log, c).contains("MB"),
            "{}",
            last(&log, c)
        );
        // not yet: an hour in, volume left
        bot.trial_hook().await;
        assert!(!last(&log, c).contains("TEST15"));
        // two hours in: the offer, once
        db.exec(
            "UPDATE users SET created_at=?1 WHERE id=?2",
            &[&(now() - 7300), &tr.id],
        )
        .unwrap();
        bot.trial_hook().await;
        assert!(
            last(&log, c).contains("<code>TEST15</code>") && last(&log, c).contains("12 ساعت"),
            "{}",
            last(&log, c)
        );
        let n = log.lock().unwrap().len();
        bot.trial_hook().await;
        assert_eq!(log.lock().unwrap().len(), n, "once");
        assert_eq!(bot.offer(c).0, 15);
        // the code is theirs: another customer cannot use it; BACK20 is nobody's yet
        assert_eq!(bot.code_percent(c, "TEST15"), Some(15));
        assert_eq!(bot.code_percent(7952, "TEST15"), None);
        assert_eq!(bot.code_percent(c, "BACK20"), None);
        // the trial ends: no second offer message (it was sent)
        db.exec(
            "UPDATE users SET expires_at=?1 WHERE id=?2",
            &[&(now() - 5), &tr.id],
        )
        .unwrap();
        let n = log.lock().unwrap().len();
        bot.clean_trials().await;
        assert!(!log.lock().unwrap()[n..]
            .iter()
            .any(|(m, v)| m == "sendMessage" && v["chat_id"] == c));
    }

    /// Keeping customers: one reminder 48 hours before the end (with the extra volume when renewed now), the end,
    /// and 5 days later the BACK20 code, which only that customer can use, once
    #[tokio::test]
    async fn the_reminder_the_renewal_gift_and_the_win_back() {
        let (bot, log) = bot().await;
        let db = bot.db();
        ux_once(db);
        db.exec("INSERT INTO plans(name,days,gb,toman,usd,conns,active,service) VALUES('M',30,50,110000,0,1,1,'vip')", &[]).unwrap();
        let plan: i64 = db.with(|c| {
            c.query_row("SELECT id FROM plans WHERE name='M'", [], |r| r.get(0))
                .unwrap()
        });
        let c = 7961;
        bot.touch(c, &from(c, "Ali", "ali"), 0);
        let u = bot.create_account(c, 50.0, 30, 1, "order #1").unwrap();
        db.exec(
            "UPDATE users SET expires_at=?1 WHERE id=?2",
            &[&(now() + 40 * 3600), &u.id],
        )
        .unwrap();
        bot.retention(now()).await;
        assert!(
            last(&log, c).contains("رو به پایان است")
                && last(&log, c).contains("\u{2066}10%\u{2069} حجم</b>")
                && last(&log, c).contains("50 گیگ"),
            "{}",
            last(&log, c)
        );
        let n = log.lock().unwrap().len();
        bot.retention(now()).await;
        assert_eq!(log.lock().unwrap().len(), n, "once a period");
        // renewed now: the plan's days and volume and 10% more volume
        let o = order(&bot, c, plan, "renew", u.id, "approved");
        bot.fulfill(o).await;
        let r = db.user(u.id).unwrap();
        assert!(
            (r.limit_gb - (50.0 + 50.0 + 5.0)).abs() < 1e-6
                || (r.limit_gb - (50.0 + 5.0)).abs() < 1e-6,
            "{}",
            r.limit_gb
        );
        assert!(
            last(&log, c).contains("هدیه‌ی تمدید به‌موقع: <b>5 گیگ</b>"),
            "{}",
            last(&log, c)
        );
        // a second renewal gets no second gift
        let lim = r.limit_gb;
        let o = order(&bot, c, plan, "renew", u.id, "approved");
        bot.fulfill(o).await;
        assert!(db.user(u.id).unwrap().limit_gb - lim < 51.0);
        // the end, then 5 days later the win-back with the code
        db.exec(
            "UPDATE users SET expires_at=?1, warned=0 WHERE id=?2",
            &[&(now() - 60), &u.id],
        )
        .unwrap();
        bot.retention(now()).await;
        assert!(last(&log, c).contains("اشتراک شما تمام شد"));
        db.exec(
            "UPDATE users SET expires_at=?1 WHERE id=?2",
            &[&(now() - 5 * 86400 - 60), &u.id],
        )
        .unwrap();
        bot.retention(now()).await;
        assert!(
            last(&log, c).contains("<code>BACK20</code>"),
            "{}",
            last(&log, c)
        );
        assert_eq!(bot.code_percent(c, "BACK20"), Some(20));
        assert_eq!(bot.code_percent(7962, "BACK20"), None);
        // its button: renewing this account with the code already on it
        tap(&bot, from(c, "Ali", "ali"), &format!("rbk:{}", u.id)).await;
        let pe = bot.pend.lock().unwrap().get(&c).cloned().unwrap();
        assert_eq!(
            (pe.discount.as_str(), pe.percent, pe.target),
            ("BACK20", 20, u.id)
        );
        // used once: delivered with it, then gone
        db.exec("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created) VALUES(?1,?2,'renew',?3,'card','88000','approved','','BACK20',?4)", &[&c, &plan, &u.id, &now()]).unwrap();
        let o: i64 = db.with(|x| {
            x.query_row("SELECT MAX(id) FROM orders", [], |r| r.get(0))
                .unwrap()
        });
        bot.fulfill(o).await;
        assert_eq!(bot.code_percent(c, "BACK20"), None);
    }

    #[tokio::test]
    async fn revenue_keeps_toman_and_dollars_apart() {
        let (bot, _log) = bot().await;
        let db = bot.db();
        for (m, amount, rf) in [
            ("card", "184000", ""),
            ("ton", "120000", "KANKI-1-1234 3500000000 abc"),
            ("stars", "90000", "nonce 450 charge"),
            ("np", "4.5", ""),
            ("zp", "50000", ""),
        ] {
            db.exec("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created) VALUES(1,1,'new',0,?1,?2,'done',?3,'',0)", &[&m, &amount, &rf]).unwrap();
        }
        db.exec("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created) VALUES(1,1,'new',0,'card','999999','pending','','',0)", &[]).unwrap();
        let r = revenue(db);
        assert_eq!(
            r,
            Revenue {
                count: 5,
                card: 234000,
                ton: 120000,
                ton_nano: 3_500_000_000,
                stars: 90000,
                star_count: 450,
                usd: 4.5
            }
        );
        assert_eq!(r.toman(), 444000);
    }

    #[tokio::test]
    async fn kanki_plans_come_once_by_themselves() {
        let (bot, _log) = bot().await;
        let db = bot.db();
        db.exec("INSERT INTO plans(name,days,gb,toman,usd,conns,active) VALUES('Old',30,20,100000,0,2,1)", &[]).unwrap();
        assert!(kanki_plans_once(db));
        let on: i64 = db.with(|c| {
            c.query_row("SELECT COUNT(*) FROM plans WHERE active=1", [], |r| {
                r.get(0)
            })
            .unwrap()
        });
        assert_eq!(on, 12);
        // the admin's later changes stay: it does not come again
        db.exec(
            "UPDATE plans SET toman=99000 WHERE active=1 AND service='vip' AND gb=50",
            &[],
        )
        .unwrap();
        assert!(!kanki_plans_once(db));
        let t: i64 = db.with(|c| {
            c.query_row(
                "SELECT toman FROM plans WHERE active=1 AND service='vip' AND gb=50",
                [],
                |r| r.get(0),
            )
            .unwrap()
        });
        assert_eq!(t, 99000);
    }

    /// 3.80: «خرید اشتراک» shows the owner's three-tier head and one full-width button a tier (▫️ V2Ray, 🔸 PRO, 👑 VIP),
    /// then the mini app's shop, then back — no custom plan up there; a tier opens its four plans, its own custom plan
    /// (locked to it) and back. No coloured balls, no core names, English digits, isolated Latin.
    #[tokio::test]
    async fn buy_shows_the_three_tiers_v2ray_first_then_each_tiers_four_plans() {
        let (bot, log) = bot().await;
        let db = bot.db();
        db.set("sub_base", "https://sub.example.com");
        kanki_plans_once(db);
        let buyer = 7201;
        bot.touch(buyer, &from(buyer, "Sara", "sara"), 0);
        db.exec(
            "UPDATE bot_users SET cfg_name='sara' WHERE tg_id=?1",
            &[&buyer],
        )
        .unwrap();
        tap(&bot, from(buyer, "Sara", "sara"), "buy").await;
        let t = last(&log, buyer);
        let seen = |x: &str| {
            x.replace(['\u{2066}', '\u{2069}', '\u{200F}'], "")
                .replace("<b>", "")
                .replace("</b>", "")
        };
        assert_eq!(
            seen(&t),
            "🛒 انتخاب نوع اشتراک

💠 اشتراک V2Ray · اقتصادی
لینک ساب پرسرعت برای وب‌گردی، دانلود، یوتیوب و اینستاگرام

💠 اشتراک آمنزیا و وایرگارد · حرفه‌ای
اتصال پایدار و ضدقطعی با یک فایل آماده؛ مناسب گیم

👑 اپلیکیشن Kanki VPN · اختصاصی
اتصال با یک کلیک، پینگ پایین و سرورهای خلوت اختصاصی

👇 سرویس خود را انتخاب کنید:"
        );
        // every Persian line of the head opens right to left (a mark or a Persian first letter)
        for line in t.lines().filter(|l| !l.is_empty()) {
            let first = line
                .trim_start_matches(|c: char| {
                    !c.is_alphabetic() && c != '\u{200F}' && c != '\u{2066}' && c != '<'
                })
                .chars()
                .next();
            assert!(
                matches!(first, Some('\u{200F}') | Some('<'))
                    || first
                        .map(|c| ('\u{0600}'..='\u{06FF}').contains(&c))
                        .unwrap_or(false),
                "{:?}",
                line
            );
        }
        let rows = last_kb(&log, buyer);
        assert_eq!(
            rows.iter().map(|r| r.len()).collect::<Vec<_>>(),
            vec![1, 1, 1, 1, 1],
            "{:?}",
            rows
        );
        let bs = buttons(&log, buyer);
        let labels: Vec<String> = bs.iter().map(|b| seen(&b.0)).collect();
        assert_eq!(
            labels,
            vec![
                "💠 اشتراک 🔸 V2Ray 🔸 اقتصادی",
                "💠 اشتراک 🔸 آمنزیا و وایرگارد 🔸 حرفه‌ای",
                "👑 اپلیکیشن 🔸 Kanki VPN 🔸 اختصاصی",
                "🛍️ فروشگاه",
                "↩️ بازگشت"
            ]
        );
        assert!(
            !labels.iter().any(|l| l.contains("پلن دلخواه")),
            "{:?}",
            labels
        );
        let data: Vec<&str> = bs.iter().map(|b| b.1.as_str()).collect();
        assert_eq!(
            data,
            vec![
                "psv:b:v",
                "psv:b:g",
                "psv:b:p",
                "https://sub.example.com/tg/?buy=1",
                "home"
            ]
        );
        for x in std::iter::once(t.as_str()).chain(bs.iter().map(|b| b.0.as_str())) {
            assert!(
                x.matches('\u{2066}').count() == x.matches('\u{2069}').count()
                    && !x.chars().any(|c| ('۰'..='۹').contains(&c)),
                "{}",
                x
            );
        }
        // each tier opens its own four plans, then its custom plan and back to the tiers
        for (code, tier, want) in [
            (
                "p",
                "vip",
                vec![
                    "\u{200F}50 گیگ · 30 روزه · 1 کاربر | 190,000 ت",
                    "\u{200F}🔥 100 گیگ · 30 روزه · 2 کاربر | 270,000 ت",
                    "\u{200F}200 گیگ · 60 روزه · 2 کاربر | 470,000 ت",
                    "\u{200F}⭐ 300 گیگ · 90 روزه · 3 کاربر | 680,000 ت",
                ],
            ),
            (
                "g",
                "pro",
                vec![
                    "\u{200F}40 گیگ · 30 روزه · 1 کاربر | 140,000 ت",
                    "\u{200F}🔥 80 گیگ · 30 روزه · 2 کاربر | 200,000 ت",
                    "\u{200F}160 گیگ · 60 روزه · 2 کاربر | 360,000 ت",
                    "\u{200F}⭐ 250 گیگ · 90 روزه · 3 کاربر | 520,000 ت",
                ],
            ),
            (
                "v",
                "basic",
                vec![
                    "\u{200F}30 گیگ · 30 روزه · 1 کاربر | 90,000 ت",
                    "\u{200F}🔥 60 گیگ · 30 روزه · 2 کاربر | 140,000 ت",
                    "\u{200F}120 گیگ · 60 روزه · 2 کاربر | 250,000 ت",
                    "\u{200F}⭐ 200 گیگ · 90 روزه · 3 کاربر | 370,000 ت",
                ],
            ),
        ] {
            tap(
                &bot,
                from(buyer, "Sara", "sara"),
                &format!("psv:b:{}", code),
            )
            .await;
            let bs = buttons(&log, buyer);
            let plans: Vec<&str> = bs
                .iter()
                .filter(|b| b.1.starts_with("pl:"))
                .map(|b| b.0.as_str())
                .collect();
            assert_eq!(plans, want, "{}", tier);
            let tail: Vec<&str> = bs.iter().skip(4).map(|b| b.1.as_str()).collect();
            assert_eq!(
                tail,
                vec![
                    format!("https://sub.example.com/tg/?buy=1&shop={}&tab=custom", tier).as_str(),
                    "psv:b"
                ],
                "{}",
                tier
            );
            // 3.82: the owner's exact copy of each tier (no server here, so no «📍 لوکیشن‌ها» block)
            let want_head = match tier {
                "vip" => "👑 اپلیکیشن 🔸 Kanki VPN 🔸 اختصاصی\n\n⚡ اتصال با یک کلیک، بدون دردسر کپی کانفیگ\nپینگ پایین و ثابت برای گیم، دی‌ان‌اس گیمینگ و سرورهای خلوت اختصاصی\n\n✨ امکانات:\n▫️ حالت گیمینگ (پینگ پایین و بدون نوسان)\n▫️ ضد فیلترینگ هوشمند\n▫️ دی‌ان‌اس گیمینگ اختصاصی\n▫️ سرورهای خلوت و پرسرعت\n\n💻 قابل نصب روی: اندروید و ویندوز\n🔑 تحویل فوری کد فعال‌سازی بعد از خرید\n\n",
                "pro" => "💠 اشتراک 🔸 آمنزیا و وایرگارد 🔸 حرفه‌ای\n\n🛡️ اتصال پایدار و ضدقطعی با یک فایل آماده\nمناسب وب‌گردی، گیم و عبور از اختلالات شدید اینترنت\n\n📱 دستگاه‌ها: اندروید · آیفون · ویندوز\n\n📲 کلاینت‌ها: AmneziaVPN · WireGuard\n\n",
                _ => "💠 اشتراک 🔸 V2Ray 🔸 اقتصادی\n\n🌐 لینک ساب اختصاصی و پرسرعت\nمناسب وب‌گردی، دانلود، یوتیوب و اینستاگرام\n\n⚙️ پروتکل: Xray\n\n📱 دستگاه‌ها: آیفون · اندروید · ویندوز\n\n📲 کلاینت‌ها: V2Box · v2rayNG · v2rayN\n\n",
            };
            let head = last(&log, buyer);
            assert!(
                seen(&head).starts_with(want_head) && !head.contains("📍"),
                "{}",
                head
            );
            assert!(head.ends_with("\n\n👇 پلن خود را انتخاب کنید:"), "{}", head);
            assert!(
                head.matches('\u{2066}').count() == head.matches('\u{2069}').count(),
                "{}",
                head
            );
            // 4.2: the plans are one green block
            assert!(
                bs.iter()
                    .filter(|b| b.1.starts_with("pl:"))
                    .all(|b| b.2 == "success"),
                "{:?}",
                bs
            );
        }
        // a first-purchase discount adds one line before the prompt of a tier's plans
        db.exec(
            "UPDATE bot_users SET offer_pct=15, offer_until=?1 WHERE tg_id=?2",
            &[&(now() + 3600), &buyer],
        )
        .unwrap();
        tap(&bot, from(buyer, "Sara", "sara"), "psv:b:p").await;
        assert!(
            last(&log, buyer).ends_with(
                "\n\n🎁 تخفیف خرید اول: <b>\u{2066}15%\u{2069}</b>\n\n👇 پلن خود را انتخاب کنید:"
            ),
            "{}",
            last(&log, buyer)
        );
        // 3.82: a PRO account: its name in the account message, the configs page, no V2Ray link and no app code
        let u = bot
            .create_account_svc(buyer, 20.0, 30, 1, "", 0, "pro")
            .unwrap();
        assert_eq!(
            (u.protocols.as_str(), u.service(), u.tier()),
            ("awg,wg", "pro", crate::access::Tier::Pro)
        );
        let at = bot.account_text(&u);
        assert!(
            at.contains("💠 آمنزیا و وایرگارد")
                && at.contains("/sub/h/")
                && !at.contains("لینک اشتراک V2Ray")
                && !at.contains("کد فعال‌سازی"),
            "{}",
            at
        );
    }

    /// 3.80: the storefront (the buy head, each tier's button and head) never shows a coloured ball or a core's name
    #[test]
    fn the_storefront_has_no_coloured_balls_and_no_core_jargon() {
        let all = std::iter::once(BUY_HEAD).chain(SERVICES.iter().flat_map(|s| [s.2, s.3]));
        for x in all {
            // 3.82: the owner's copy names Xray (the V2Ray head's protocol) and WireGuard (the PRO head's client)
            for bad in [
                "🔵",
                "🟣",
                "🟡",
                "Hysteria2",
                "AWG",
                "Basic",
                "BASIC",
                "⚡ PRO",
            ] {
                assert!(!x.contains(bad), "{:?} in {:?}", bad, x);
            }
            assert!(
                !x.split(|c: char| !c.is_ascii_alphanumeric())
                    .any(|w| w == "WG"),
                "{}",
                x
            );
            assert_eq!(
                x.matches('\u{2066}').count(),
                x.matches('\u{2069}').count(),
                "{}",
                x
            );
            assert!(!x.chars().any(|c| ('۰'..='۹').contains(&c)), "{}", x);
        }
    }

    /// A fake toncenter (v3): /transactions lists `txs`, or the one whose hash is asked for
    async fn fake_toncenter(txs: Arc<Mutex<Vec<Value>>>) -> String {
        let router = axum::Router::new()
            .route(
                "/transactions",
                axum::routing::get(
                    move |axum::extract::Query(q): axum::extract::Query<
                        HashMap<String, String>,
                    >| {
                        let txs = txs.clone();
                        async move {
                            let all = txs.lock().unwrap().clone();
                            let list: Vec<Value> = match q.get("hash") {
                                Some(h) => all
                                    .into_iter()
                                    .filter(|t| {
                                        crate::util::b64decode(t["hash"].as_str().unwrap_or(""))
                                            .map(hex::encode)
                                            .as_deref()
                                            == Some(h.as_str())
                                    })
                                    .collect(),
                                None => all,
                            };
                            axum::Json(json!({"transactions": list}))
                        }
                    },
                ),
            )
            .route(
                "/transactionsByMessage",
                axum::routing::get(|| async { axum::Json(json!({"transactions": []})) }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        format!("http://{}", addr)
    }

    const MY_TON: &str = "UQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqEBI";

    fn ton_tx(hash_byte: u8, nano: u64, comment: &str, at: i64) -> Value {
        let hash = crate::util::b64(&[hash_byte; 32]);
        let me = "0:83DFD552E63729B472FCBCC8C45EBCC6691702558B68EC7527E1BA403A0F31A8";
        json!({"account": me, "hash": hash, "now": at,
            "description": {"aborted": false, "credit_ph": {"credit": nano.to_string()}},
            "in_msg": {"source": "0:ABCD", "destination": me, "value": nano.to_string(), "bounced": false,
                "message_content": {"decoded": {"type": "text_comment", "comment": comment}}},
            "out_msgs": [], "finality": "finalized"})
    }

    /// A buyer with a name, a plan of 80,000 toman chosen, prices of today cached (271,500 toman a dollar, 1.17 $ a TON)
    async fn paying(bot: &Bot, buyer: i64) -> i64 {
        let db = bot.db();
        db.set("rate_usd_toman", "271500");
        db.set("rate_ton_usd", "1.17");
        db.set("rate_at", &now().to_string());
        db.set("rate_src", "Exir");
        if all_plans(db).is_empty() {
            crate::shop::load_standard(db);
            // the admin priced the 50 GB VIP plan at 80,000 (the numbers below are worked out for it)
            db.exec("UPDATE plans SET toman=80000 WHERE active=1 AND service='vip' AND gb=50 AND conns=1", &[]).unwrap();
        }
        bot.touch(buyer, &from(buyer, "Ali", "ali"), 0);
        db.exec(
            "UPDATE bot_users SET cfg_name=?1 WHERE tg_id=?2",
            &[&format!("ali{}", buyer), &buyer],
        )
        .unwrap();
        let pid: i64 = db.with(|c| {
            c.query_row(
                "SELECT id FROM plans WHERE toman=80000 AND active=1",
                [],
                |r| r.get(0),
            )
            .unwrap()
        });
        tap(bot, from(buyer, "Ali", "ali"), &format!("pl:{}", pid)).await;
        pid
    }

    /// 3.81: every curated plan's invoice opens «📦 پلن N گیگ · N روزه · N کاربر» then the tier's new label, never a
    /// Latin tier word between the number and «گیگ» nor the old 🛡️ BASIC / ⚡ PRO; the TON button is short enough to
    /// sit beside «💳 کارت به کارت» on a 360 px phone, and a saved long label goes once
    #[tokio::test]
    async fn the_invoice_head_reads_right_to_left_and_the_ton_button_fits() {
        let (bot, log) = bot().await;
        let db = bot.db();
        db.set("card_on", "1");
        db.set("card_number", "6037000011112222");
        db.set("ton_on", "1");
        db.set("ton_address", MY_TON);
        let buyer = 7351;
        paying(&bot, buyer).await;
        let ids: Vec<(i64, String, f64, i64, i64)> = db.with(|c| {
            let mut st = c
                .prepare("SELECT id,service,gb,days,conns FROM plans WHERE active=1 ORDER BY id")
                .unwrap();
            let rows = st
                .query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })
                .unwrap();
            rows.map(|r| r.unwrap()).collect()
        });
        assert_eq!(ids.len(), crate::shop::CURATED.len());
        for (id, svc, gb, days, users) in ids {
            tap(&bot, from(buyer, "Ali", "ali"), &format!("pl:{}", id)).await;
            let t = last(&log, buyer);
            let plain = t.replace(['\u{2066}', '\u{2069}', '\u{200F}'], "");
            let label = match svc.as_str() {
                "basic" => "💠 V2Ray",
                "pro" => "💠 آمنزیا و وایرگارد",
                _ => "👑 Kanki VPN",
            };
            assert!(
                plain.starts_with(&format!(
                    "<b>🧾 فاکتور خرید</b>\n\n▫️ سرویس: <b>{}</b>\n▫️ حجم: <b>{} گیگ</b>\n▫️ مدت: <b>{} روز</b>\n▫️ کاربر همزمان: <b>{}</b>\n\n💰 مبلغ: ",
                    label, gb, days, users
                )),
                "{}",
                t
            );
            for bad in [
                "· BASIC گیگ",
                "· PRO گیگ",
                "· VIP گیگ",
                "🛡️ BASIC",
                "⚡ PRO",
                "BASIC",
                "تأیید خودکار",
            ] {
                assert!(!plain.contains(bad), "{} in {}", bad, t);
            }
            assert!(
                t.matches('\u{2066}').count() == t.matches('\u{2069}').count(),
                "{}",
                t
            );
            let bs = buttons(&log, buyer);
            let pay: Vec<&str> = bs
                .iter()
                .filter(|b| b.1.starts_with("pay:"))
                .map(|b| b.1.as_str())
                .collect();
            assert_eq!(&pay[..2], &["pay:card", "pay:ton"], "{:?}", bs);
            let ton = bs
                .iter()
                .find(|b| b.1 == "pay:ton")
                .map(|b| b.0.clone())
                .unwrap_or_default();
            assert_eq!(ton.replace(['\u{2066}', '\u{2069}'], ""), "💎 پرداخت TON");
            assert!(
                ton.chars().count() <= 16 && !ton.contains("تأیید خودکار"),
                "{}",
                ton
            );
            assert!(
                bs.iter()
                    .any(|b| b.1 == "pay:card" && b.0 == "💳 کارت به کارت"),
                "{:?}",
                bs
            );
        }
        // a long label saved before 3.81 is cleared once; a short label the admin sets later stays
        db.set("btn_pay_ton", "💎 پرداخت با TON (تأیید خودکار)");
        db.set("bot_ux_v10", "");
        ux_once(db);
        assert_eq!(db.get("btn_pay_ton"), "");
        db.set("btn_pay_ton", "💎 TON");
        ux_once(db);
        assert_eq!(db.get("btn_pay_ton"), "💎 TON");
    }

    /// 3.82: three strict, independent tiers. PRO has no V2Ray config at all; each tier head lists the countries of
    /// the servers tagged for it (a server's role must run the tier's cores; an Iran entry never counts; no block
    /// when a tier has none); «تست رایگان» offers the app's VIP trial (nothing made in the bot) and the V2Ray one
    #[tokio::test]
    async fn the_three_strict_tiers_deliver_only_their_own() {
        let (bot, log) = bot().await;
        let db = bot.db();
        db.set("sub_base", "https://sub.example.com");
        kanki_plans_once(db);
        ux_once(db);
        // no server yet: no locations block in any tier head
        for svc in ["basic", "pro", "vip"] {
            assert!(!tier_head(&bot.app, svc).contains("📍"), "{}", svc);
        }
        let info = r#"{"awg_pub":"YXdncHViYXdncHViYXdncHViYXdncHViYXdncHViYXc=","awg_port":"51821","hy2_port":"8443"}"#;
        db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online,role,allowed_tiers) VALUES
            ('de','DE','https://x','198.51.100.8','t','custom',?1,1,'hybrid','basic,pro,vip'),
            ('nl','NL','https://y','198.51.100.9','t','custom',?1,1,'antifilter','basic,pro,vip'),
            ('se','SE','https://z','198.51.100.10','t','custom',?1,1,'gaming','vip'),
            ('ir','IR','https://w','198.51.100.11','t','custom',?1,1,'iran','basic,pro,vip'),
            ('fi','FI','https://v','198.51.100.12','t','custom',?1,1,'hybrid','basic,pro,vip')", &[&info]).unwrap();
        db.exec("UPDATE nodes SET enabled=0 WHERE id='fi'", &[])
            .unwrap();
        db.set("exit_geo", &json!({"de": {"cc": "DE"}, "nl": {"cc": "NL"}, "se": {"cc": "SE"}, "ir": {"cc": "IR"}, "fi": {"cc": "FI"}}).to_string());
        let f = crate::amnezia::flag;
        let block = |svc: &str| {
            tier_head(&bot.app, svc)
                .split("📍 لوکیشن‌ها:\n\u{200F}")
                .nth(1)
                .unwrap_or("")
                .to_string()
        };
        assert_eq!(
            block("basic"),
            format!("{} آلمان   ·   {} هلند", f("DE"), f("NL"))
        );
        assert_eq!(block("pro"), format!("{} آلمان", f("DE")));
        assert_eq!(
            block("vip"),
            format!(
                "{} آلمان   ·   {} هلند   ·   {} سوئد",
                f("DE"),
                f("NL"),
                f("SE")
            )
        );
        // the head the customer sees carries them
        let buyer = 7361;
        bot.touch(buyer, &from(buyer, "Ali", "ali"), 0);
        db.exec(
            "UPDATE bot_users SET cfg_name='ali' WHERE tg_id=?1",
            &[&buyer],
        )
        .unwrap();
        tap(&bot, from(buyer, "Ali", "ali"), "psv:b:g").await;
        let head = last(&log, buyer);
        assert!(
            head.replace('\u{200F}', "")
                .contains(&format!("📍 لوکیشن‌ها:\n{} آلمان", f("DE")))
                && !head.contains("هلند")
                && !head.contains("سوئد"),
            "{}",
            head
        );

        // PRO never receives a V2Ray config or link; V2Ray never AmneziaVPN / WireGuard; VIP only the app
        let b = bot
            .create_account_svc(buyer, 20.0, 30, 1, "", 0, "basic")
            .unwrap();
        let p = bot
            .create_account_svc(buyer, 20.0, 30, 1, "", 0, "pro")
            .unwrap();
        let v = bot
            .create_account_svc(buyer, 20.0, 30, 1, "", 0, "vip")
            .unwrap();
        assert!(b.strict && p.strict && v.strict);
        assert!(!crate::api::v2_groups(&bot.app, &b).is_empty());
        assert!(
            crate::api::v2_groups(&bot.app, &p).is_empty()
                && crate::xray::panel::user_links(&bot.app, &p).is_empty(),
            "{}",
            p.protocols
        );
        assert!(crate::api::links_text(&bot.app, &p).is_none());
        for (u, v2, wg, code) in [
            (&b, true, false, false),
            (&p, false, true, false),
            (&v, false, false, true),
        ] {
            assert_eq!(
                (u.shows_v2(), u.shows_wg(), u.shows_code()),
                (v2, wg, code),
                "{:?}",
                u.tier()
            );
            let d = crate::api::web_data(&bot.app, u);
            assert_eq!(d["sections"]["v2ray"].as_bool(), Some(v2), "{}", d);
            assert_eq!(d["v2"].as_array().map(|a| a.is_empty()), Some(!v2), "{}", d);
            assert!(d.get("code").is_none(), "{}", d);
            let t = bot.account_text(u);
            assert_eq!(t.contains("🔗 <b>لینک اشتراک</b>"), v2, "{}", t);
            assert_eq!(t.contains("🔗 <b>صفحه‌ی کانفیگ‌ها</b>"), wg, "{}", t);
            assert_eq!(t.contains(&u.sub_code()), code, "{}", t);
        }
        // the V2Ray link of the PRO account answers nothing to a V2Ray client (no config in it)
        let (_, _, lines) = {
            use tower::ServiceExt;
            let r = crate::api::master_router(bot.app.clone())
                .oneshot(
                    axum::http::Request::get(format!("/sub/{}/v2all", p.sub_code()))
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let st = r.status();
            let bytes = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
            (st, (), String::from_utf8_lossy(&bytes).to_string())
        };
        assert!(
            !lines.contains("vless://")
                && !lines.contains("hysteria2://")
                && !lines.contains("hy2://"),
            "{}",
            lines
        );

        // «تست رایگان» in the bot: ONE account with both services the bot sells (V2Ray + AmneziaWG / WireGuard), straight
        // away, 500 MB for 2 hours; the VIP trial is the Kanki app's own (no VIP choice in the bot). An older
        // message's «trial:k» / «trial:v» button gives the same trial.
        db.set("trial_on", "1");
        let c = 7362;
        bot.touch(c, &from(c, "Sara", "sara"), 0);
        db.exec("UPDATE bot_users SET cfg_name='sara' WHERE tg_id=?1", &[&c])
            .unwrap();
        tap(&bot, from(c, "Sara", "sara"), "trial").await;
        assert!(
            !buttons(&log, c)
                .iter()
                .any(|b| b.1 == "trial:k" || b.0.contains("VIP")),
            "{:?}",
            buttons(&log, c)
        );
        let tr = db
            .users_of_tg(c)
            .into_iter()
            .find(|u| u.notes == "trial")
            .unwrap();
        assert_eq!(
            (tr.protocols.as_str(), tr.combo_trial(), tr.shows_code()),
            ("xray,hy2,awg,wg", true, false)
        );
        assert!(
            (tr.expires_at - now() - 2 * 3600).abs() < 5
                && (tr.limit_gb * 1024.0 - 500.0).abs() < 1.0,
            "{:?}",
            (tr.expires_at, tr.limit_gb)
        );
        let t = last(&log, c);
        assert!(
            t.contains("لینک اشتراک") && t.contains("/sub/h/") && !t.contains("کد ورود"),
            "{}",
            t
        );
        assert!(
            buttons(&log, c)
                .iter()
                .any(|b| b.1 == format!("amz:{}", tr.id))
                && buttons(&log, c).iter().any(|b| b.0 == "📋 کپی لینک اشتراک"),
            "{:?}",
            buttons(&log, c)
        );
        // it lands on the servers of both tiers it tries, and its page shows both (never the app's code)
        let on: Vec<String> = crate::api::user_nodes(&bot.app, &tr)
            .into_iter()
            .map(|n| n.id)
            .collect();
        assert!(
            on.contains(&"de".to_string())
                && on.contains(&"nl".to_string())
                && !on.contains(&"se".to_string()),
            "{:?}",
            on
        );
        assert!(!crate::api::v2_groups(&bot.app, &tr).is_empty());
        let d = crate::api::web_data(&bot.app, &tr);
        assert!(
            d["sections"]["v2ray"] == true && d["sections"]["amnezia"] == true,
            "{}",
            d
        );
        // bought as آمنزیا و وایرگارد: the trial account becomes a strict PRO account (its V2Ray goes)
        bot.set_service(tr.id, "pro", false).unwrap();
        db.exec("UPDATE users SET notes='' WHERE id=?1", &[&tr.id])
            .unwrap();
        let bought = db.user(tr.id).unwrap();
        assert_eq!(
            (
                bought.protocols.as_str(),
                bought.tier(),
                bought.shows_v2(),
                bought.shows_wg()
            ),
            ("awg,wg", crate::access::Tier::Pro, false, true)
        );
        let c2 = 7363;
        bot.touch(c2, &from(c2, "Reza", "reza"), 0);
        db.exec(
            "UPDATE bot_users SET cfg_name='reza' WHERE tg_id=?1",
            &[&c2],
        )
        .unwrap();
        tap(&bot, from(c2, "Reza", "reza"), "trial:k").await;
        let tr = db
            .users_of_tg(c2)
            .into_iter()
            .find(|u| u.notes == "trial")
            .unwrap();
        assert!(tr.combo_trial());
    }

    fn last_order(bot: &Bot, buyer: i64) -> (i64, String, String, String) {
        bot.db().with(|c| {
            c.query_row(
                "SELECT id,method,status,ref FROM orders WHERE tg_id=?1 ORDER BY id DESC LIMIT 1",
                [buyer],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap()
        })
    }

    #[tokio::test]
    async fn ton_is_delivered_only_for_its_own_payment_on_the_chain() {
        let (bot, log) = bot().await;
        let db = bot.db();
        let txs = Arc::new(Mutex::new(vec![]));
        db.set("toncenter_url", &fake_toncenter(txs.clone()).await);
        db.set("ton_on", "1");
        db.set("ton_address", MY_TON);
        let buyer = 7301;
        paying(&bot, buyer).await;
        // the plan page shows the TON button and the amount at today's price
        assert!(
            buttons(&log, buyer).iter().any(|b| b.1 == "pay:ton"),
            "{:?}",
            buttons(&log, buyer)
        );
        assert!(
            last(&log, buyer).contains("0.252 TON"),
            "{}",
            last(&log, buyer)
        );
        tap(&bot, from(buyer, "Ali", "ali"), "pay:ton").await;
        let (oid, m, st, rf) = last_order(&bot, buyer);
        assert_eq!((m.as_str(), st.as_str()), ("ton", "waiting"));
        let memo = rf.split_whitespace().next().unwrap().to_string();
        assert!(
            memo.starts_with(&format!("KANKI-{}-", oid)) && rf.ends_with(" 252000000"),
            "{}",
            rf
        );
        let t = last(&log, buyer);
        assert!(
            t.contains("0.252 TON") && t.contains(&memo) && t.contains(MY_TON),
            "{}",
            t
        );
        let kb = log
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(m, _)| m == "editMessageText")
            .map(|x| x.1["reply_markup"].to_string())
            .unwrap();
        assert!(
            kb.contains(&format!(
                "https://app.tonkeeper.com/transfer/{}?amount=252000000&text={}",
                MY_TON, memo
            )),
            "{}",
            kb
        );
        // nothing on the chain yet; a payment of someone else (no comment) is not this order's
        txs.lock().unwrap().push(ton_tx(1, 252_000_000, "", now()));
        tap_id(
            &bot,
            from(buyer, "Ali", "ali"),
            &format!("tchk:{}", oid),
            "q1",
        )
        .await;
        assert!(
            answers(&log, "q1")[0].contains("هنوز"),
            "{:?}",
            answers(&log, "q1")
        );
        assert!(db.users_of_tg(buyer).is_empty());
        // 3.70: the comment must be the order's exactly (another case is not it)
        txs.lock()
            .unwrap()
            .push(ton_tx(9, 252_000_000, &memo.to_lowercase(), now()));
        tap_id(
            &bot,
            from(buyer, "Ali", "ali"),
            &format!("tchk:{}", oid),
            "q1b",
        )
        .await;
        assert_eq!(last_order(&bot, buyer).2, "waiting");
        assert!(db.users_of_tg(buyer).is_empty());
        // its own comment and amount: delivered once
        txs.lock()
            .unwrap()
            .push(ton_tx(2, 252_000_000, &memo, now()));
        tap_id(
            &bot,
            from(buyer, "Ali", "ali"),
            &format!("tchk:{}", oid),
            "q2",
        )
        .await;
        assert_eq!(last_order(&bot, buyer).2, "done");
        assert_eq!(db.users_of_tg(buyer).len(), 1);
        assert!(log.lock().unwrap().iter().any(|(m, v)| m == "sendMessage"
            && v["text"].as_str().unwrap_or("").contains("پرداخت شما رسید")));
        // the same transaction cannot pay a second order (sent as a link)
        tap(&bot, from(buyer, "Ali", "ali"), "buy").await;
        paying(&bot, buyer).await;
        tap(&bot, from(buyer, "Ali", "ali"), "pay:ton").await;
        let (oid2, ..) = last_order(&bot, buyer);
        assert!(oid2 > oid);
        say(
            &bot,
            from(buyer, "Ali", "ali"),
            &format!(
                "https://tonviewer.com/transaction/{}",
                hex::encode([2u8; 32])
            ),
        )
        .await;
        assert!(last(&log, buyer).contains("⚠️"), "{}", last(&log, buyer));
        assert_eq!(last_order(&bot, buyer).2, "waiting");
        // the ledger keeps the payment used for good, even when the first order's ref no longer names it
        let used: i64 = db.with(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM pay_tx WHERE method='ton' AND oid=?1",
                [oid],
                |r| r.get(0),
            )
            .unwrap()
        });
        assert_eq!(used, 1);
        db.exec("UPDATE orders SET ref='' WHERE id=?1", &[&oid])
            .unwrap();
        assert!(bot.tx_used(&crate::util::b64(&[2u8; 32])));
        assert_eq!(db.users_of_tg(buyer).len(), 1);
        // a payment short of the amount, with the right comment: not delivered, the admins decide
        let memo2 = last_order(&bot, buyer)
            .3
            .split_whitespace()
            .next()
            .unwrap()
            .to_string();
        txs.lock()
            .unwrap()
            .push(ton_tx(3, 200_000_000, &memo2, now()));
        bot.ton_check(oid2, None).await.unwrap();
        assert_eq!(last_order(&bot, buyer).2, "pending");
        assert!(
            buttons(&log, ADMIN)
                .iter()
                .any(|b| b.1 == format!("ap:{}", oid2)),
            "{:?}",
            buttons(&log, ADMIN)
        );
        assert!(
            last(&log, ADMIN).contains("کمتر از مبلغ"),
            "{}",
            last(&log, ADMIN)
        );
        assert_eq!(db.users_of_tg(buyer).len(), 1);
        // 3.85: a claim the chain does not settle alone takes its transaction only when an admin approves it
        let short = crate::pay::tx_key(&crate::util::b64(&[3u8; 32]));
        let taken = |db: &crate::db::Db| -> Option<i64> {
            db.with(|c| {
                c.query_row("SELECT oid FROM pay_tx WHERE id=?1", [&short], |r| r.get(0))
                    .ok()
            })
        };
        assert_eq!(taken(db), None);
        assert!(
            !bot.tx_used(&crate::util::b64(&[3u8; 32])),
            "a claim waiting for an admin does not hold the payment"
        );
        tap(&bot, from(ADMIN, "Admin", "admin"), &format!("ap:{}", oid2)).await;
        assert_eq!(taken(db), Some(oid2));
        assert_eq!(last_order(&bot, buyer).2, "done");
        // another pending order naming the same transaction cannot be approved with it
        let oid3 = db.with(|c| {
            c.execute("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created) VALUES(?1,1,'new',0,'ton','1','pending',?2,'',?3)",
                rusqlite::params![buyer, format!("KANKI-0-1 1 {}", crate::util::b64(&[3u8; 32])), now()]).unwrap();
            c.last_insert_rowid()
        });
        assert_eq!(
            bot.decide(oid3, "approved"),
            Err("payment already used".to_string())
        );
        assert_eq!(
            bot.order(oid3).map(|o| o.6),
            Some("pending".to_string()),
            "the refusal rolls the decision back"
        );
        // a TON address with a wrong checksum is not saved
        tap(&bot, from(ADMIN, "Admin", "admin"), "set:ton_address").await;
        say(
            &bot,
            from(ADMIN, "Admin", "admin"),
            "UQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqEBJ",
        )
        .await;
        assert_eq!(db.get("ton_address"), MY_TON);
    }

    #[tokio::test]
    async fn only_the_first_message_makes_a_newcomer() {
        let (bot, _log) = bot().await;
        let f = json!({"id": 8801, "first_name": "N"});
        assert!(bot.touch(8801, &f, 0));
        assert!(!bot.touch(8801, &json!({"id": 8801, "first_name": "M"}), 0));
        let name: String = bot.db().with(|c| {
            c.query_row("SELECT name FROM bot_users WHERE tg_id=8801", [], |r| {
                r.get(0)
            })
            .unwrap()
        });
        assert_eq!(name, "M");
    }

    /// 3.85: only a person in a private chat reaches the bot: a group, a channel post or no sender does nothing
    #[tokio::test]
    async fn only_private_chats_reach_the_bot() {
        let (bot, log) = bot().await;
        let n = log.lock().unwrap().len();
        let group = json!({"id": -1001, "type": "supergroup"});
        bot.on_message(
            &json!({"from": from(ADMIN, "Admin", "admin"), "chat": group, "text": "/start"}),
        )
        .await;
        bot.on_message(&json!({"from": from(ADMIN, "Admin", "admin"), "chat": {"id": ADMIN, "type": "channel"}, "text": "/admin"})).await;
        bot.on_message(&json!({"from": {"id": 0}, "chat": {"id": 0}, "text": "/start"}))
            .await;
        bot.on_callback_inner(&json!({"id": "g", "from": from(ADMIN, "Admin", "admin"), "data": "adm", "message": {"message_id": 5, "chat": group}})).await;
        assert_eq!(
            log.lock().unwrap().len(),
            n,
            "{:?}",
            &log.lock().unwrap()[n..]
        );
        let known: i64 = bot.db().with(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM bot_users WHERE tg_id IN (?1, 0)",
                [ADMIN],
                |r| r.get(0),
            )
            .unwrap()
        });
        assert_eq!(known, 0, "nobody is recorded from a group");
        // the same in the private chat works
        say(&bot, from(ADMIN, "Admin", "admin"), "/start").await;
        assert!(log.lock().unwrap().len() > n);
    }

    /// 3.85: an upgrade invoice whose quote ran out starts no payment (card shown or gateway order): a fresh upgrade
    /// prices it again
    #[tokio::test]
    async fn a_stale_upgrade_invoice_starts_no_payment() {
        let (bot, log) = bot().await;
        let db = bot.db();
        let buyer = 7351;
        paying(&bot, buyer).await;
        db.set("ton_on", "1");
        db.set("ton_address", MY_TON);
        db.set("card_on", "1");
        db.set("card_number", "6037991234567890");
        let u = bot
            .create_account_svc(buyer, 20.0, 30, 1, "", 0, "basic")
            .unwrap();
        let t = now();
        let inv = db.with(|c| {
            c.execute("INSERT INTO plans(name,days,gb,toman,usd,conns,countries,active,category,service,old_toman,made,quote_exp,quote_ratio) VALUES('up',30,50,90000,0,1,0,2,?1,'vip',190000,?2,?3,0.5)",
                rusqlite::params![format!("upgrade:{}:1", u.id), t - 3 * 3600, t - 3600]).unwrap();
            c.last_insert_rowid()
        });
        let orders = |db: &crate::db::Db| -> i64 {
            db.with(|c| {
                c.query_row("SELECT COUNT(*) FROM orders WHERE tg_id=?1", [buyer], |r| {
                    r.get(0)
                })
                .unwrap()
            })
        };
        for m in ["pay:card", "pay:ton"] {
            bot.pend.lock().unwrap().insert(
                buyer,
                Pending {
                    plan: inv,
                    kind: "upgrade".into(),
                    target: u.id,
                    ..Default::default()
                },
            );
            tap(&bot, from(buyer, "Ali", "ali"), m).await;
            assert!(
                last(&log, buyer).contains("معتبر نیست"),
                "{}: {}",
                m,
                last(&log, buyer)
            );
            assert!(
                !last(&log, buyer).contains("TON</b>") && !last(&log, buyer).contains("شماره کارت"),
                "{}",
                last(&log, buyer)
            );
        }
        assert_eq!(orders(db), 0);
        // the same invoice within its time: the card page shows
        db.exec(
            "UPDATE plans SET quote_exp=?1, quote_ratio=0 WHERE id=?2",
            &[&(t + 3600), &inv],
        )
        .unwrap();
        bot.pend.lock().unwrap().insert(
            buyer,
            Pending {
                plan: inv,
                kind: "upgrade".into(),
                target: u.id,
                ..Default::default()
            },
        );
        tap(&bot, from(buyer, "Ali", "ali"), "pay:card").await;
        assert!(
            last(&log, buyer).contains("شماره کارت"),
            "{}",
            last(&log, buyer)
        );
        // an admin's edit never reaches an invoice row (active 2): its price stays what the customer was quoted
        tap(
            &bot,
            from(ADMIN, "Admin", "admin"),
            &format!("pe:{}:toman", inv),
        )
        .await;
        say(&bot, from(ADMIN, "Admin", "admin"), "1").await;
        assert!(
            last(&log, ADMIN).contains("مقدار نادرست"),
            "{}",
            last(&log, ADMIN)
        );
        assert_eq!(
            db.with(|c| c
                .query_row("SELECT toman FROM plans WHERE id=?1", [inv], |r| r
                    .get::<_, i64>(0))
                .unwrap()),
            90_000
        );
    }

    #[tokio::test]
    async fn stars_are_delivered_only_when_telegram_says_paid() {
        let (bot, log) = bot().await;
        let db = bot.db();
        db.set("stars_on", "1");
        let buyer = 7401;
        paying(&bot, buyer).await;
        // the Stars and TON amounts each alone on a line, isolated left to right
        assert!(
            last(&log, buyer).contains("\n⭐️ معادل: <b>\u{2066}23 Stars\u{2069}</b>"),
            "{}",
            last(&log, buyer)
        );
        tap(&bot, from(buyer, "Ali", "ali"), "pay:stars").await;
        let (oid, m, st, rf) = last_order(&bot, buyer);
        assert_eq!((m.as_str(), st.as_str()), ("stars", "waiting"));
        let inv = log
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(m, _)| m == "sendInvoice")
            .map(|x| x.1.clone())
            .unwrap();
        assert_eq!(
            (
                inv["currency"].as_str(),
                inv["prices"][0]["amount"].as_i64()
            ),
            (Some("XTR"), Some(23))
        );
        let payload = inv["payload"].as_str().unwrap().to_string();
        assert_eq!(
            payload,
            format!("kk:{}:{}", oid, rf.split_whitespace().next().unwrap())
        );
        let pre = |id: &str, uid: i64, total: i64, payload: &str| json!({"id": id, "from": from(uid, "Ali", "ali"), "currency": "XTR", "total_amount": total, "invoice_payload": payload});
        let pre_ok = |id: &str| {
            log.lock()
                .unwrap()
                .iter()
                .rev()
                .find(|(m, v)| m == "answerPreCheckoutQuery" && v["pre_checkout_query_id"] == id)
                .map(|x| x.1["ok"].as_bool().unwrap())
                .unwrap()
        };
        // Telegram asks first: a changed amount, another customer or a made-up order are refused
        bot.on_pre_checkout(&pre("p1", buyer, 1, &payload)).await;
        assert!(!pre_ok("p1"));
        bot.on_pre_checkout(&pre("p2", 9999, 23, &payload)).await;
        assert!(!pre_ok("p2"));
        bot.on_pre_checkout(&pre("p3", buyer, 23, &format!("kk:{}:guess", oid)))
            .await;
        assert!(!pre_ok("p3"));
        bot.on_pre_checkout(&pre("p4", buyer, 23, &payload)).await;
        assert!(pre_ok("p4"));
        // tapping pay is not paying: nothing until Telegram's own successful_payment
        assert!(db.users_of_tg(buyer).is_empty());
        let paid = |uid: i64, total: i64, charge: &str| {
            json!({"from": from(uid, "Ali", "ali"), "chat": {"id": uid},
            "successful_payment": {"currency": "XTR", "total_amount": total, "invoice_payload": payload, "telegram_payment_charge_id": charge}})
        };
        bot.on_stars_paid(&paid(buyer, 23, "ch1")).await;
        assert_eq!(last_order(&bot, buyer).2, "done");
        assert_eq!(db.users_of_tg(buyer).len(), 1);
        // the same payment again: nothing more
        bot.on_stars_paid(&paid(buyer, 23, "ch1")).await;
        assert_eq!(db.users_of_tg(buyer).len(), 1);
        // a payment for an order that is no longer waiting: given back
        bot.on_stars_paid(&paid(buyer, 23, "ch2")).await;
        assert!(log
            .lock()
            .unwrap()
            .iter()
            .any(|(m, v)| m == "refundStarPayment" && v["telegram_payment_charge_id"] == "ch2"));
        assert_eq!(db.users_of_tg(buyer).len(), 1);
    }

    #[tokio::test]
    async fn a_bot_admin_changes_only_the_bots_own_settings() {
        let (bot, _log) = bot().await;
        let db = bot.db();
        db.set("totp_on", "1");
        db.set("ip_allow", "10.0.0.0/8");
        let a = || from(ADMIN, "Admin", "admin");
        // made-up button data for the panel's own settings: nothing changes, nothing is asked
        tap(&bot, a(), "set:api_key").await;
        say(&bot, a(), "attackerchosenkey0123456789").await;
        tap(&bot, a(), "tg:totp_on").await;
        tap(&bot, a(), "rs:ip_allow").await;
        tap(&bot, a(), "set:bot_token").await;
        say(&bot, a(), "1:evil").await;
        assert!(!crate::auth::legacy_key_matches(
            db,
            "attackerchosenkey0123456789"
        ));
        assert_eq!(
            (db.get("totp_on").as_str(), db.get("ip_allow").as_str()),
            ("1", "10.0.0.0/8")
        );
        assert_ne!(db.get("bot_token"), "1:evil");
        // the bot's own still work
        tap(&bot, a(), "set:support").await;
        say(&bot, a(), "@help").await;
        assert_eq!(db.get("support"), "@help");
        let before = db.on("trial_on");
        tap(&bot, a(), "tg:trial_on").await;
        assert_ne!(db.on("trial_on"), before);
    }

    #[tokio::test]
    async fn a_last_discount_use_goes_to_one_order_only() {
        let (bot, log) = bot().await;
        let db = bot.db();
        db.set("stars_on", "1");
        db.exec(
            "INSERT INTO discounts(code,percent,uses_left) VALUES('ONE',50,1)",
            &[],
        )
        .unwrap();
        for buyer in [7691, 7692] {
            paying(&bot, buyer).await;
            tap(&bot, from(buyer, "Ali", "ali"), "disc").await;
            say(&bot, from(buyer, "Ali", "ali"), "ONE").await;
            tap(&bot, from(buyer, "Ali", "ali"), "pay:stars").await;
        }
        let codes: Vec<String> = db.with(|c| {
            let mut s = c
                .prepare("SELECT discount FROM orders WHERE tg_id IN (7691,7692) ORDER BY id")
                .unwrap();
            let v: Vec<String> = s
                .query_map([], |r| r.get(0))
                .unwrap()
                .filter_map(|x| x.ok())
                .collect();
            v
        });
        assert_eq!(
            codes,
            vec!["ONE".to_string(), String::new()],
            "{:?} {}",
            codes,
            last(&log, 7692)
        );
    }

    /// 4.1: a receipt is for what the customer was told to pay: neither a dearer plan opened afterwards, nor a campaign
    /// or a price that changed meanwhile, moves it; the same receipt never stands for two orders, whoever sends it
    #[tokio::test]
    async fn a_receipt_is_for_its_own_quote_and_counts_once() {
        let (bot, log) = bot().await;
        let db = bot.db();
        db.set("card_on", "1");
        db.set("card_number", "6037000011112222");
        let plan = |name: &str, toman: i64| {
            db.with(|c| {
                c.execute("INSERT INTO plans(name,days,gb,toman,usd,conns,active,service) VALUES(?1,30,10,?2,1,1,1,'vip')", rusqlite::params![name, toman]).unwrap();
                c.last_insert_rowid()
            })
        };
        let (cheap, dear) = (plan("cheap", 100_000), plan("dear", 900_000));
        let (a, z) = (|| from(7711, "Ali", "ali"), || from(7712, "Zed", "zed"));
        for f in [a(), z()] {
            let id = f["id"].as_i64().unwrap();
            bot.touch(id, &f, 0);
            db.exec(
                "UPDATE bot_users SET cfg_name=?1 WHERE tg_id=?2",
                &[&format!("u{}", id), &id],
            )
            .unwrap();
        }
        let photo = |f: Value, uniq: &str, size: i64| {
            let chat = f["id"].clone();
            json!({"from": f, "chat": {"id": chat}, "photo": [{"file_id": "s"}, {"file_id": format!("f-{}", uniq), "file_unique_id": uniq, "width": 720, "height": 1280, "file_size": size}]})
        };
        let orders = || {
            db.rows(
                "SELECT id, tg_id, plan_id, amount FROM orders ORDER BY id",
                [],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .unwrap()
        };
        // told to pay the cheap plan; the dear one opened and the cheap one's price raised before the receipt
        tap(&bot, a(), &format!("pl:{}", cheap)).await;
        tap(&bot, a(), "pay:card").await;
        tap(&bot, a(), &format!("pl:{}", dear)).await;
        db.exec("UPDATE plans SET toman=150000 WHERE id=?1", &[&cheap])
            .unwrap();
        bot.on_message(&photo(a(), "R1", 90_001)).await;
        let o = orders();
        assert_eq!(o.len(), 1);
        assert_eq!((o[0].1, o[0].2, o[0].3.as_str()), (7711, cheap, "100000"));
        // another customer sends the very same receipt: refused, and their own one is taken after it
        tap(&bot, z(), &format!("pl:{}", dear)).await;
        tap(&bot, z(), "pay:card").await;
        bot.on_message(&photo(z(), "R1", 90_001)).await;
        assert_eq!(orders().len(), 1);
        assert!(last(&log, 7712).contains("قبلاً ثبت شده"));
        // the same picture uploaded again (a new id, the same size): taken, and the admin is told of the first one
        bot.on_message(&photo(z(), "R2", 90_001)).await;
        assert_eq!(orders().len(), 2);
        let seen = last(&log, ADMIN);
        assert!(
            seen.contains(&format!("#{}", o[0].0))
                && seen.contains("اولین خرید")
                && seen.contains("900,000"),
            "{}",
            seen
        );
        // a rejected receipt may be sent once more
        assert_eq!(bot.decide(o[0].0, "rejected"), Ok(true));
        tap(&bot, a(), &format!("pl:{}", cheap)).await;
        tap(&bot, a(), "pay:card").await;
        bot.on_message(&photo(a(), "R1", 90_001)).await;
        let o = orders();
        assert_eq!((o.len(), o[2].3.as_str()), (3, "150000"));
        assert!(last(&log, ADMIN).contains("1 رسید ردشده"));
    }

    /// A transaction is the same one as a link, in capitals or with a slash after it
    #[test]
    fn a_transaction_is_known_by_its_id() {
        let h = "a1b2c3d4e5f60718293a4b5c6d7e8f90";
        for x in [
            h.to_string(),
            h.to_uppercase(),
            format!("https://tronscan.org/#/transaction/{}", h),
            format!("https://tonviewer.com/transaction/{}/", h.to_uppercase()),
            format!("https://x.example/tx?hash={}", h),
        ] {
            assert_eq!(Proof::tx(&x).id, format!("tx:{}", h), "{}", x);
        }
        assert!(Proof::photo(&json!({"photo": [{"file_id": "x"}]}))
            .id
            .is_empty());
    }

    /// 4.1: the row of an earlier custom purchase stays (its order names it), and a button can carry any plan id: it is
    /// for sale only while its price is today's
    #[tokio::test]
    async fn an_old_custom_plan_is_not_sold_at_its_old_price() {
        let (bot, _log) = bot().await;
        let db = bot.db();
        let id = crate::shop::custom_plan(db, "vip", 50, 30, 1).unwrap();
        assert!(bot.plan_on_sale(id).is_some());
        db.exec("UPDATE plans SET toman=toman-5000 WHERE id=?1", &[&id])
            .unwrap();
        assert!(bot.plan_on_sale(id).is_none() && bot.plan(id).is_some());
        // today's price again, and custom purchases switched off
        db.exec("UPDATE plans SET toman=toman+5000 WHERE id=?1", &[&id])
            .unwrap();
        assert!(bot.plan_on_sale(id).is_some());
        db.set("cp_on", "0");
        assert!(bot.plan_on_sale(id).is_none());
    }

    #[tokio::test]
    async fn the_connection_guide_by_device_and_app() {
        let (bot, log) = bot().await;
        let db = bot.db();
        let tg = 7501;
        bot.touch(tg, &from(tg, "Reza", "reza"), 0);
        let u = bot.create_account(tg, 50.0, 30, 1, "test").unwrap();
        db.set("app_link", "https://example.com/kanki.apk");
        // Android: the Kanki app first when it is the only way (no V2Ray or AmneziaVPN server here), with the login code; Windows offers it only with a https link
        assert_eq!(bot.how_apps(&u, "a").first(), Some(&"k"));
        assert!(!bot.how_apps(&u, "w").contains(&"k") && !bot.how_apps(&u, "i").contains(&"k"));
        db.set("win_link", "https://github.com/x/KankiVPN-Setup.exe");
        assert_eq!(bot.how_apps(&u, "w").first(), Some(&"k"));
        tap(&bot, from(tg, "Reza", "reza"), &format!("hw:{}:a", u.id)).await;
        let bs = buttons(&log, tg);
        assert_eq!(
            (bs[0].0.as_str(), bs[0].2.as_str()),
            ("📱 اپلیکیشن کانکی وی‌پی‌ان", "success"),
            "{:?}",
            bs
        );
        tap(&bot, from(tg, "Reza", "reza"), &format!("hw:{}:a:k", u.id)).await;
        assert!(last(&log, tg).contains(&u.sub_code()), "{}", last(&log, tg));
        // an app that is not offered for this account (no WireGuard server here): refused
        tap_id(
            &bot,
            from(tg, "Reza", "reza"),
            &format!("hw:{}:i:g", u.id),
            "qg",
        )
        .await;
        assert!(answers(&log, "qg")[0].contains("برای سرویس شما نیست"));
        // a tutorial pinned to «Kanki · Android» comes with it; the admin pins it with a switch
        bot.save_guides(&[json!({"id": 1, "title": "Kanki", "kind": "text", "file": "", "caption": "ویدیوی کانکی"})]);
        tap(&bot, from(ADMIN, "Admin", "admin"), "gwt:1:k:a").await;
        assert_eq!(bot.guide(1).unwrap()["for"], json!(["k:a"]));
        tap(&bot, from(tg, "Reza", "reza"), &format!("hw:{}:a:k", u.id)).await;
        assert_eq!(last(&log, tg), "ویدیوی کانکی");
        tap(&bot, from(ADMIN, "Admin", "admin"), "gwt:1:k:a").await;
        assert_eq!(bot.guide(1).unwrap()["for"], json!([]));
        // the account's buttons: the devices first, no rename; the V2Ray link comes as one message with how to add it
        let kb = bot.acct_kb(&u, vec![]).to_string();
        assert!(
            kb.contains(&format!("hw:{}:a", u.id)) && !kb.contains("ren:"),
            "{}",
            kb
        );
        // 3.85: the V2Ray link is the Basic tier's (a VIP account is never offered it; a typed button is refused)
        tap_id(
            &bot,
            from(tg, "Reza", "reza"),
            &format!("cfg:{}:v", u.id),
            "qv",
        )
        .await;
        assert!(
            answers(&log, "qv")
                .iter()
                .any(|a| a.contains("جزو سرویس شما نیست")),
            "{:?}",
            answers(&log, "qv")
        );
        let basic = bot
            .create_account_svc(tg, 20.0, 30, 1, "", 0, "basic")
            .unwrap();
        tap(
            &bot,
            from(tg, "Reza", "reza"),
            &format!("cfg:{}:v", basic.id),
        )
        .await;
        let t = last(&log, tg);
        assert!(
            t.contains("🔗 لینک اشتراک") && t.contains("/sub/h/"),
            "{}",
            t
        );
        // a stopped account gets nothing; an admin may still fetch it
        bot.db()
            .exec("UPDATE users SET enabled=0 WHERE id=?1", &[&basic.id])
            .unwrap();
        let off = bot.db().user(basic.id).unwrap();
        assert!(
            !delivers(&off, "v", false) && delivers(&off, "v", true) && !delivers(&off, "w", true)
        );
    }

    /// 3.83: the VIP (Kanki app) delivery and renewal keyboard is four short rows: the code, Android | Windows,
    /// subscription management | support, then «back to the app» only for an order from the app. No iPhone, no device
    /// chooser, no duplicate download, no account page or tutorial; BASIC and PRO keep their device chooser.
    #[tokio::test]
    async fn the_vip_delivery_keyboard_is_short_and_clean() {
        let (bot, _log) = bot().await;
        let tg = 7561;
        bot.touch(tg, &from(tg, "Nika", "nika"), 0);
        bot.db().set("app_link", "https://example.com/kanki.apk");
        bot.db()
            .set("win_link", "https://example.com/KankiVPN-Setup.exe");
        bot.db().set("support", "@kanki_support");
        // a general video tutorial exists: it must still stay out of the VIP delivery
        bot.db().set(
            "guides",
            &json!([{ "id": 1, "file": "f", "title": "t", "for": [] }]).to_string(),
        );
        let vip = bot
            .create_account_svc(tg, 20.0, 30, 1, "", 0, "vip")
            .unwrap();
        let rows_of = |kb: &Value| -> Vec<Vec<(String, String)>> {
            kb["inline_keyboard"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| {
                    r.as_array()
                        .unwrap()
                        .iter()
                        .map(|b| {
                            let to = b["copy_text"]["text"]
                                .as_str()
                                .or(b["url"].as_str())
                                .or(b["web_app"]["url"].as_str())
                                .or(b["callback_data"].as_str())
                                .unwrap_or("");
                            (b["text"].as_str().unwrap_or("").to_string(), to.to_string())
                        })
                        .collect()
                })
                .collect()
        };
        for head in [bot.tx("txt_bought"), bot.tx("txt_renewed")] {
            let (t, kb) = bot.delivery(&head, &vip, "VIP 20 GB");
            tg_html_ok(&t).unwrap_or_else(|e| panic!("{}: {}", e, t));
            assert!(!t.contains("دستگاه خود را انتخاب کنید"), "{}", t);
            let rows = rows_of(&kb);
            let labels: Vec<Vec<&str>> = rows
                .iter()
                .map(|r| r.iter().map(|b| b.0.as_str()).collect())
                .collect();
            let mini = crate::miniapp::url(&bot.app);
            let want: Vec<Vec<&str>> = if mini.starts_with("https://") {
                vec![
                    vec!["📋 کپی کد ورود"],
                    vec!["🤖 دانلود اندروید", "💻 دانلود ویندوز"],
                    vec!["👤 مدیریت اشتراک", "💬 پشتیبانی"],
                ]
            } else {
                vec![
                    vec!["📋 کپی کد ورود"],
                    vec!["🤖 دانلود اندروید", "💻 دانلود ویندوز"],
                    vec!["💬 پشتیبانی"],
                ]
            };
            assert_eq!(labels, want, "{:?}", rows);
            // the targets: the bare code, the two downloads, the support chat
            assert_eq!(rows[0][0].1, vip.sub_code());
            assert_eq!(
                (rows[1][0].1.as_str(), rows[1][1].1.as_str()),
                (
                    "https://example.com/kanki.apk",
                    "https://example.com/KankiVPN-Setup.exe"
                )
            );
            assert_eq!(rows[2].last().unwrap().1, "https://t.me/kanki_support");
            let all = kb.to_string();
            for gone in [
                "آیفون",
                "hw:",
                "guide1",
                "/sub/h/",
                "صفحه‌ی حساب",
                "آموزش ویدیویی",
                "بازگشت به اپلیکیشن",
            ] {
                assert!(!all.contains(gone), "{} in {}", gone, all);
            }
        }
        // only one download configured: the row keeps just that one; none: no download row at all
        bot.db().set("win_link", "");
        let (_, kb) = bot.delivery("✅", &vip, "P");
        assert_eq!(
            rows_of(&kb)[1]
                .iter()
                .map(|b| b.0.as_str())
                .collect::<Vec<_>>(),
            vec!["🤖 دانلود اندروید"]
        );
        bot.db().set("app_link", "");
        let (_, kb) = bot.delivery("✅", &vip, "P");
        assert!(!kb.to_string().contains("دانلود"), "{}", kb);
        assert_eq!(rows_of(&kb)[0][0].0, "📋 کپی کد ورود");
        // BASIC and PRO keep their own delivery: the device chooser with iPhone and the account page
        for svc in ["basic", "pro"] {
            let u = bot.create_account_svc(tg, 20.0, 30, 1, "", 0, svc).unwrap();
            let (t, kb) = bot.delivery("✅", &u, "P");
            let all = kb.to_string();
            assert!(
                all.contains(&format!("hw:{}:i", u.id))
                    && all.contains("🍏 آیفون")
                    && all.contains("/sub/h/"),
                "{}: {}",
                svc,
                all
            );
            assert!(t.contains("دستگاه خود را انتخاب کنید"), "{}", t);
            assert!(!all.contains("کپی کد فعال‌سازی اپ"), "{}", all);
        }
    }

    /// 3.66: the delivery as the tier: the activation code always (alone in its <code>), the V2Ray subscription link
    /// only for a V2Ray or combined account, the account page as a button with no code in it; the device menu marks
    /// the tier's apps; v2rayNG comes from its GitHub release with two direct files, AmneziaVPN from Google Play
    #[tokio::test]
    async fn the_delivery_and_the_guides_follow_the_tier() {
        let (bot, log) = bot().await;
        let tg = 7551;
        // one server with AmneziaWG, so a gaming account can use AmneziaVPN
        bot.db().exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info) VALUES('local','DE','','','t','panel',?1)", &[&r#"{"awg_pub":"k","awg_port":"51821"}"#]).unwrap();
        bot.touch(tg, &from(tg, "Mina", "mina"), 0);
        let v = bot
            .create_account_svc(tg, 20.0, 30, 1, "", 0, "basic")
            .unwrap();
        let g = bot
            .create_account_svc(tg, 20.0, 30, 1, "", 0, "pro")
            .unwrap();
        let c = bot
            .create_account_svc(tg, 20.0, 30, 1, "", 0, "vip")
            .unwrap();
        let code_of = |u: &User| format!("<code>{}</code>", u.sub_code());
        // 3.82: V2Ray only the V2Ray link; آمنزیا و وایرگارد only the AmneziaVPN backup and the configs page; Kanki VPN
        // only the app's activation code and its downloads (no subscription link at all)
        bot.db().set("app_link", "https://example.com/kanki.apk");
        bot.db()
            .set("win_link", "https://example.com/KankiVPN-Setup.exe");
        for (u, sub, app) in [(&v, true, false), (&g, false, false), (&c, false, true)] {
            let (t, kb) = bot.delivery("✅ <b>خرید</b>", u, "P");
            tg_html_ok(&t).unwrap_or_else(|e| panic!("{}: {}", e, t));
            // the code and the link are isolated left to right outside their <code>
            assert!(!t.contains("<pre"), "{}", t);
            assert_eq!(
                t.contains(&format!("\u{2066}{}\u{2069}", code_of(u)))
                    && t.contains("کد ورود اپلیکیشن"),
                app,
                "{:?}: {}",
                u.tier(),
                t
            );
            let link = crate::api::account_link(&bot.app, u);
            assert_eq!(
                t.contains(&format!("\u{2066}<code>{}</code>\u{2069}", link)),
                // 4.2: the PRO account's page has the same address; a VIP one has none
                !app,
                "{:?}: {}",
                u.tier(),
                t
            );
            assert_eq!(t.contains("🔗 <b>لینک اشتراک</b>"), sub, "{}", t);
            // the one-tap copy buttons, as for the tier, with the bare values
            let rows = kb["inline_keyboard"].as_array().unwrap().clone();
            let copies: Vec<(String, String)> = rows
                .iter()
                .flat_map(|r| r.as_array().unwrap().clone())
                .filter_map(|b| {
                    b["copy_text"]["text"]
                        .as_str()
                        .map(|x| (b["text"].as_str().unwrap_or("").to_string(), x.to_string()))
                })
                .collect();
            assert_eq!(
                copies
                    .iter()
                    .any(|x| x.0 == "📋 کپی کد ورود" && x.1 == u.sub_code()),
                app,
                "{:?}",
                copies
            );
            assert_eq!(
                copies
                    .iter()
                    .any(|x| x.0 == "📋 کپی لینک اشتراک" && x.1 == link),
                sub,
                "{:?}",
                copies
            );
            let datas: Vec<String> = rows
                .iter()
                .flat_map(|r| r.as_array().unwrap().clone())
                .map(|b| b.to_string())
                .collect();
            let pro = u.tier() == crate::access::Tier::Pro;
            assert_eq!(
                datas.iter().any(|x| x.contains(&format!("amz:{}", u.id))),
                pro,
                "{:?}",
                datas
            );
            assert_eq!(
                t.contains("صفحه‌ی کانفیگ‌ها") && t.contains("/sub/h/"),
                pro,
                "{}",
                t
            );
            assert_eq!(
                datas.iter().any(|x| x.contains("kanki.apk"))
                    && datas.iter().any(|x| x.contains("KankiVPN-Setup.exe")),
                app,
                "{:?}",
                datas
            );
            assert_eq!(t.contains("🔗 <b>لینک اشتراک</b>"), sub, "{}", t);
            if app {
                assert!(
                    !t.contains("/sub/") && !copies.iter().any(|x| x.1.contains("/sub/")),
                    "VIP gets no sublink: {}",
                    t
                );
            }
            // the account page: a URL button, hashed, never the code (3.83: not under a VIP delivery, its keyboard is short)
            let urls: Vec<String> = rows
                .iter()
                .flat_map(|r| r.as_array().unwrap().clone())
                .filter_map(|b| b["url"].as_str().map(|x| x.to_string()))
                .collect();
            assert_eq!(
                urls.iter().any(|x| x.contains("/sub/h/")),
                !app,
                "{:?}",
                urls
            );
            assert!(!urls.iter().any(|x| x.contains(&u.code)), "{:?}", urls);
            // the trial delivery and the service details are valid Telegram HTML too
            let (tt, _) = bot.trial_delivery(u, 300, 3);
            tg_html_ok(&tt).unwrap_or_else(|e| panic!("{}: {}", e, tt));
            tg_html_ok(&bot.account_msg(u))
                .unwrap_or_else(|e| panic!("{}: {}", e, bot.account_msg(u)));
            // the account message and its buttons say the same
            assert_eq!(bot.account_text(u).contains("🔗 <b>لینک اشتراک</b>"), sub);
            if !sub {
                assert!(!bot
                    .acct_kb(u, vec![])
                    .to_string()
                    .contains(&format!("cfg:{}:v", u.id)));
            }
        }
        // every Persian line of a sent message starts right to left; the copied code stays clean
        bot.send(tg, &bot.delivery("✅ <b>خرید</b>", &c, "P").0, None)
            .await;
        let sent = log
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(m, x)| m == "sendMessage" && x["chat_id"] == tg)
            .map(|x| x.1.clone())
            .unwrap();
        assert!(sent["_rlm"].as_u64().unwrap_or(0) >= 3, "{}", sent);
        assert!(sent["text"].as_str().unwrap().contains(&code_of(&c)));
        // the mark of a line that opens a box goes inside the box, never in front of the tag
        let marked = rtl_lines("📥 <b>فایل</b>\n<blockquote expandable>📱 متن</blockquote>");
        assert!(
            marked.contains("<blockquote expandable>\u{200F}📱")
                && !marked.contains("\u{200F}<blockquote"),
            "{}",
            marked
        );
        tg_html_ok(&marked).unwrap();
        // the device menu of a PRO account: AmneziaVPN first, never a V2Ray app nor the Kanki app (VIP only)
        let (t, rows) = bot.how_device(&g, "a");
        assert!(t.contains("🤖 اندروید") && t.contains("آمنزیا"), "{}", t);
        let first = &rows[0][0];
        assert!(
            first.0.contains("AmneziaVPN")
                && first.1.starts_with("@success@")
                && first.1.ends_with(":z"),
            "{:?}",
            rows
        );
        assert!(
            !rows.iter().flatten().any(|b| b.1.ends_with(":k")),
            "{:?}",
            rows
        );
        // a BASIC account: the V2Ray app only (no AmneziaVPN backup, no Kanki app)
        let (_, rows) = bot.how_device(&v, "a");
        assert!(
            rows.iter().flatten().any(|b| b.1.ends_with(":v"))
                && !rows
                    .iter()
                    .flatten()
                    .any(|b| b.1.ends_with(":z") || b.1.ends_with(":k")),
            "{:?}",
            rows
        );
        assert!(!bot
            .acct_kb(&v, vec![])
            .to_string()
            .contains(&format!("amz:{}", v.id)));
        // v2rayNG on Android: the two files and the release page, no Google Play
        tap(&bot, from(tg, "Mina", "mina"), &format!("hw:{}:a:v", v.id)).await;
        let t = last(&log, tg);
        assert!(
            !t.contains("گوگل‌پلی")
                && !t.contains("Google Play")
                && t.contains(&crate::api::account_link(&bot.app, &v)),
            "{}",
            t
        );
        let kb = last_kb(&log, tg);
        let urls: Vec<(String, String)> = kb
            .iter()
            .flatten()
            .filter_map(|b| {
                b["url"]
                    .as_str()
                    .map(|u| (b["text"].as_str().unwrap_or("").to_string(), u.to_string()))
            })
            .collect();
        for (label, url) in [
            ("⬇️ v2rayNG (64 بیتی)", V2RAYNG_ARM64),
            ("⬇️ همه‌ی گوشی‌ها", V2RAYNG_UNIVERSAL),
        ] {
            assert!(
                urls.iter().any(|x| x.0 == label && x.1 == url),
                "{} {:?}",
                label,
                urls
            );
        }
        assert!(
            urls.iter().all(|x| !x.1.contains("play.google.com")),
            "{:?}",
            urls
        );
        // AmneziaVPN on Android: Google Play, with its button
        tap(&bot, from(tg, "Mina", "mina"), &format!("hw:{}:a:z", g.id)).await;
        let msgs: Vec<Value> = log
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, x)| m == "sendMessage" && x["chat_id"] == tg)
            .map(|x| x.1.clone())
            .collect();
        let amz = msgs
            .iter()
            .rev()
            .find(|x| x["text"].as_str().unwrap_or("").contains("AmneziaVPN"))
            .unwrap();
        assert!(
            amz["reply_markup"].to_string().contains(AMNEZIA_PLAY)
                && amz["reply_markup"]
                    .to_string()
                    .contains("دانلود از Google Play"),
            "{}",
            amz
        );
        let steps = amz["text"].as_str().unwrap();
        assert!(
            ["1️⃣", "2️⃣", "3️⃣", "4️⃣"].iter().all(|n| steps.contains(n)) && !steps.contains("5️⃣"),
            "{}",
            steps
        );
        tg_html_ok(steps).unwrap_or_else(|e| panic!("{}: {}", e, steps));
    }

    #[test]
    fn persian_lines_start_right_to_left_and_nothing_else_changes() {
        let t = "1️⃣ v2rayNG رو نصب کنید.\n<code>https://x.test/sub/h/ab</code>\n\n<pre>کد\nخط دوم</pre>\nline only\n\u{200F}قبلاً";
        let r = rtl_lines(t);
        let lines: Vec<&str> = r.split('\n').collect();
        assert_eq!(lines[0], "\u{200F}1️⃣ v2rayNG رو نصب کنید.");
        assert_eq!(
            lines[1], "<code>https://x.test/sub/h/ab</code>",
            "a link alone is left as it is"
        );
        assert_eq!(lines[2], "");
        assert_eq!(
            (lines[3], lines[4]),
            ("<pre>کد", "خط دوم</pre>"),
            "nothing inside <pre>"
        );
        assert_eq!(lines[5], "line only");
        assert_eq!(lines[6], "\u{200F}قبلاً", "never twice");
        // a code inside a Persian line: the mark is before the line, outside the tag
        let r = rtl_lines("کد: <code>kanki-1-123</code>");
        assert!(r.starts_with('\u{200F}') && r.contains("<code>kanki-1-123</code>"));
        // a plain-text call (no HTML) and a message too long with the marks are sent as they are
        let mut plain = json!({"text": "سلام"});
        rtl_body(&mut plain);
        assert_eq!(plain["text"], "سلام");
        let long = "س\n".repeat(2048);
        let mut big = json!({"text": long.clone(), "parse_mode": "HTML"});
        rtl_body(&mut big);
        assert_eq!(big["text"].as_str().unwrap(), long);
    }

    #[test]
    fn a_card_number_is_copied_as_digits() {
        assert_eq!(card_digits(" 6037-9918 1234 5678 "), "6037991812345678");
        assert_eq!(card_digits("IR12 0000 0000"), "IR12 0000 0000");
        let g = grid((0..5).map(|i| b(&i.to_string(), "x")).collect(), 3);
        assert_eq!(g.iter().map(|r| r.len()).collect::<Vec<_>>(), vec![3, 2]);
    }

    /// A fake Telegram that says «too many requests» to the first `busy` calls, then takes them
    async fn busy_telegram(busy: usize) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let n2 = n.clone();
        let router = axum::Router::new().route("/:bot/:method", axum::routing::post(move || {
            let n = n2.clone();
            async move {
                let i = n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                axum::Json(if i < busy { json!({"ok": false, "error_code": 429, "description": "Too Many Requests: retry after 1", "parameters": {"retry_after": 1}}) } else { json!({"ok": true, "result": {"message_id": 7}}) })
            }
        }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        (format!("http://{}", addr), n)
    }

    fn bot_at(app: Arc<App>, api: &str, token: &str) -> Bot {
        Bot {
            app,
            token: token.into(),
            admins: vec![ADMIN],
            http: reqwest::Client::new(),
            api: api.into(),
            waits: Mutex::new(HashMap::new()),
            pend: Mutex::new(HashMap::new()),
            answered: Mutex::new(Default::default()),
            gifts: Mutex::new(HashMap::new()),
            camp_notes: Mutex::new(HashMap::new()),
            order_msgs: Mutex::new(HashMap::new()),
            members: Mutex::new(HashMap::new()),
            me_name: Mutex::new(String::new()),
            screens: Mutex::new(HashMap::new()),
        }
    }

    #[tokio::test]
    async fn telegram_is_asked_again_and_the_token_never_shows() {
        let (bot, log) = bot().await;
        // «too many requests» twice: the message still goes, after the wait Telegram asked for
        let (api, n) = busy_telegram(2).await;
        let b2 = bot_at(bot.app.clone(), &api, "SECRET123TOKEN");
        assert!(b2.send(7, "hi", None).await.is_some());
        assert_eq!(n.load(std::sync::atomic::Ordering::SeqCst), 3);
        // Telegram cannot be reached: the error says why without the address (it holds the token)
        let b3 = bot_at(bot.app.clone(), "http://127.0.0.1:1", "SECRET123TOKEN");
        let e = b3
            .call_res("sendMessage", json!({"chat_id": 7, "text": "x"}))
            .await
            .unwrap_err();
        assert!(
            !e.contains("SECRET123TOKEN") && !e.contains("/bot"),
            "{}",
            e
        );
        // one customer tapping too fast is held after 20 taps in 10 seconds; an admin never
        let tap_u =
            |id: i64| json!({"callback_query": {"id": "f", "from": {"id": id}, "data": "home"}});
        assert!((0..20).all(|_| bot.flood(&tap_u(7601)).is_none()));
        assert!(bot.flood(&tap_u(7601)).is_some());
        assert!((0..30).all(|_| bot.flood(&tap_u(ADMIN)).is_none()));
        // a payment is never held
        assert!(bot
            .flood(&json!({"message": {"from": {"id": 7601}, "successful_payment": {}}}))
            .is_none());
        // renaming from an old button: only the admin
        let tg = 7602;
        bot.touch(tg, &from(tg, "Nima", "nima"), 0);
        let u = bot.create_account(tg, 10.0, 30, 1, "x").unwrap();
        tap_id(
            &bot,
            from(tg, "Nima", "nima"),
            &format!("ren:{}", u.id),
            "qr",
        )
        .await;
        assert!(answers(&log, "qr")[0].contains("پشتیبانی"));
        say(&bot, from(tg, "Nima", "nima"), "hacked1").await;
        assert_ne!(bot.db().user(u.id).unwrap().username, "hacked1");
        // discount codes: 5 tries an hour
        for _ in 0..5 {
            tap(&bot, from(tg, "Nima", "nima"), "disc").await;
            say(&bot, from(tg, "Nima", "nima"), "GUESS").await;
            assert!(last(&log, tg).contains("معتبر نیست"), "{}", last(&log, tg));
        }
        tap(&bot, from(tg, "Nima", "nima"), "disc").await;
        say(&bot, from(tg, "Nima", "nima"), "GUESS").await;
        assert!(last(&log, tg).contains("یک ساعت بعد"), "{}", last(&log, tg));
    }

    #[tokio::test]
    async fn kanki_plans_replace_the_listed_ones() {
        let (bot, log) = bot().await;
        let db = bot.db();
        db.exec("INSERT INTO plans(name,days,gb,toman,usd,conns,active) VALUES('Old',30,10,50000,0,1,1)", &[]).unwrap();
        tap(&bot, from(ADMIN, "Admin", "admin"), "pkp").await;
        db.exec("INSERT INTO plans(name,days,gb,toman,usd,conns,active) VALUES('Sold',30,10,60000,0,1,1)", &[]).unwrap();
        let sold: i64 = db.with(|c| {
            c.query_row("SELECT id FROM plans WHERE name='Sold'", [], |r| r.get(0))
                .unwrap()
        });
        order(&bot, 9, sold, "new", 0, "done");
        assert!(
            last(&log, ADMIN).contains("<b>12</b> پلن"),
            "{}",
            last(&log, ADMIN)
        );
        tap(&bot, from(ADMIN, "Admin", "admin"), "pkpy").await;
        let on: Vec<(String, i64, String, String, String)> = db.with(|c| { let mut s = c.prepare("SELECT name,toman,badge,category,service FROM plans WHERE active=1 ORDER BY id").unwrap();
            let v = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap().filter_map(|x| x.ok()).collect(); v });
        assert_eq!(on.len(), 12);
        assert!(on
            .iter()
            .any(|p| p.1 == 270000 && p.2 == crate::shop::BADGE_OFFER && p.4 == "vip"));
        assert!(on
            .iter()
            .any(|p| p.1 == 680000 && p.2 == crate::shop::BADGE_BEST && p.4 == "vip"));
        assert!(on
            .iter()
            .any(|p| p.1 == 200000 && p.2 == crate::shop::BADGE_OFFER && p.4 == "pro"));
        assert!(on
            .iter()
            .any(|p| p.1 == 90000 && p.2.is_empty() && p.4 == "basic"));
        // the replaced plans are gone, sold or not (the order keeps what it needs of its plan)
        let left = |n: &str| {
            db.with(|c| {
                c.query_row("SELECT COUNT(*) FROM plans WHERE name=?1", [n], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
            })
        };
        assert_eq!((left("Old"), left("Sold")), (0, 0));
    }

    #[tokio::test]
    async fn the_menu_never_wipes_a_delivered_config() {
        let (bot, log) = bot().await;
        let c = 7702;
        let tap_on = |text: &str, data: &str| {
            json!({"id": "q", "from": from(c, "Ali", "ali"), "data": data,
            "message": {"message_id": 55, "chat": {"id": c}, "text": text}})
        };
        let count = |m: &str| {
            log.lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .filter(|(x, v)| x == m && v["chat_id"] == c)
                .count()
        };
        // «main menu» under the subscription message: a new menu, the subscription stays
        bot.on_callback(&tap_on(
            "🔗 لینک اشتراک: https://panel.example.com/sub/abc/v2",
            "home",
        ))
        .await;
        assert_eq!((count("editMessageText"), count("sendMessage")), (0, 1));
        // under a plain menu: edited in place, no new message
        bot.on_callback(&tap_on("از منوی زیر استفاده کنید", "home"))
            .await;
        assert_eq!((count("editMessageText"), count("sendMessage")), (1, 1));
        // under a config file: a new message too
        bot.on_callback(&json!({"id": "q2", "from": from(c, "Ali", "ali"), "data": "home", "message": {"message_id": 56, "chat": {"id": c}, "document": {"file_id": "x"}}})).await;
        assert_eq!((count("editMessageText"), count("sendMessage")), (1, 2));
    }

    /// Telegram that refuses every premium emoji on a button (the owner's Premium ended)
    async fn no_premium_telegram() -> (String, Log) {
        let log: Log = Arc::new(Mutex::new(vec![]));
        let l2 = log.clone();
        let router = axum::Router::new().route("/:bot/:method", axum::routing::post(move |axum::extract::Path((_b, m)): axum::extract::Path<(String, String)>, body: String| {
            let l = l2.clone();
            async move {
                let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let refuse = body.contains("icon_custom_emoji_id");
                l.lock().unwrap_or_else(|e| e.into_inner()).push((m, v));
                axum::Json(if refuse { json!({"ok": false, "error_code": 400, "description": "Bad Request: custom emoji can't be used by the bot"}) } else { json!({"ok": true, "result": {"message_id": 7}}) })
            }
        }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        (format!("http://{}", addr), log)
    }

    #[tokio::test]
    async fn a_button_gets_its_premium_emoji() {
        let (bot, log) = bot().await;
        const ID: &str = "5368324170671202286";
        // the admin opens the button and sends a message with a premium emoji in it
        tap(&bot, from(ADMIN, "Admin", "admin"), "bic:renew").await;
        bot.on_message(&json!({"from": from(ADMIN, "Admin", "admin"), "chat": {"id": ADMIN}, "text": "🔥",
            "entities": [{"type": "custom_emoji", "offset": 0, "length": 2, "custom_emoji_id": ID}]})).await;
        assert_eq!(
            crate::buttons::icons(bot.db())
                .get("renew")
                .map(|s| s.as_str()),
            Some(ID)
        );
        // beside «trial» without one it is not used: the row keeps its plain emoji
        let c = 7701;
        say(&bot, from(c, "Sara", "sara"), "/start").await;
        assert!(
            !log.lock()
                .unwrap()
                .iter()
                .any(|(_, v)| v["chat_id"] == c && v.to_string().contains(ID)),
            "a row of mixed icons"
        );
        crate::buttons::set_icon(bot.db(), "trial", Some("5368324170671202287"));
        // a customer's menu: the emoji on the button, the plain one of its text gone
        say(&bot, from(c, "Sara", "sara"), "/start").await;
        let l = log.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let (_, v) = l
            .iter()
            .rev()
            .find(|(m, v)| {
                m == "sendMessage"
                    && v["chat_id"] == c
                    && v["reply_markup"]["inline_keyboard"].is_array()
            })
            .expect("a menu");
        let btn = v["reply_markup"]["inline_keyboard"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|r| r.as_array().unwrap().clone())
            .find(|b| b["icon_custom_emoji_id"] == ID)
            .expect("the renew button has the emoji");
        assert_eq!(btn["text"], "تمدید اشتراک");
        crate::buttons::set_icon(bot.db(), "trial", None);
        // a text that is not a premium emoji is refused and nothing changes
        tap(&bot, from(ADMIN, "Admin", "admin"), "bic:trial").await;
        say(&bot, from(ADMIN, "Admin", "admin"), "🔥").await;
        assert!(
            last(&log, ADMIN).contains("پریمیوم نیست"),
            "{}",
            last(&log, ADMIN)
        );
        assert!(!crate::buttons::icons(bot.db()).contains_key("trial"));
        // a message text keeps its premium emoji
        tap(&bot, from(ADMIN, "Admin", "admin"), "set:welcome").await;
        bot.on_message(&json!({"from": from(ADMIN, "Admin", "admin"), "chat": {"id": ADMIN}, "text": "سلام 🔥",
            "entities": [{"type": "custom_emoji", "offset": 5, "length": 2, "custom_emoji_id": ID}]})).await;
        assert_eq!(
            bot.db().get("welcome"),
            format!("سلام <tg-emoji emoji-id=\"{}\">🔥</tg-emoji>", ID)
        );

        // Telegram refuses premium emoji: the customer still gets the message, with the plain buttons
        let (api, log2) = no_premium_telegram().await;
        let b2 = bot_at(bot.app.clone(), &api, "T");
        assert!(b2
            .send(c, "menu", Some(ik(vec![vec![b(&b2.bt("renew"), "renew")]])))
            .await
            .is_some());
        let sent: Vec<Value> = log2
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|x| x.1.clone())
            .collect();
        assert_eq!(sent.len(), 2);
        assert_eq!(
            sent[1]["reply_markup"]["inline_keyboard"][0][0]["text"],
            "🔄 تمدید اشتراک"
        );
        // and a new emoji is not saved
        assert!(!b2.try_icon(ADMIN, "trial", ID).await);
        assert!(!crate::buttons::icons(bot.db()).contains_key("trial"));
    }

    /// The answers Telegram got for one button tap (callback id)
    fn answers(log: &Log, qid: &str) -> Vec<String> {
        log.lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(m, v)| {
                m == "answerCallbackQuery" && v["callback_query_id"].as_str() == Some(qid)
            })
            .map(|(_, v)| v["text"].as_str().unwrap_or("").to_string())
            .collect()
    }

    async fn tap_id(bot: &Bot, f: Value, data: &str, qid: &str) {
        let chat = f["id"].clone();
        bot.on_callback(&json!({"id": qid, "from": f, "data": data, "message": {"message_id": 5, "chat": {"id": chat}}})).await;
    }

    #[tokio::test]
    async fn a_tap_is_answered_at_once_and_only_an_alert_waits_for_its_handler() {
        let (bot, log) = bot().await;
        let c = 7911;
        bot.touch(c, &from(c, "Sara", "sara"), 0);
        // a menu tap: one empty answer, sent together with the work (never after the menu was redrawn)
        tap_id(&bot, from(c, "Sara", "sara"), "buy", "q-buy").await;
        assert_eq!(answers(&log, "q-buy"), vec![String::new()]);
        let pos = |m: &str| {
            log.lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .position(|(x, v)| {
                    x == m && (m != "answerCallbackQuery" || v["callback_query_id"] == "q-buy")
                })
        };
        assert!(
            pos("answerCallbackQuery").is_some() && pos("editMessageText").is_some(),
            "{:?}",
            log.lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|x| x.0.clone())
                .collect::<Vec<_>>()
        );
        // a payment check of an order that is not this customer's: the handler's own alert, still exactly one answer
        tap_id(&bot, from(c, "Sara", "sara"), "chk:999999", "q-chk").await;
        let a = answers(&log, "q-chk");
        assert_eq!(a.len(), 1, "{:?}", a);
        // an unknown button from an old message is answered too (the button stops loading)
        tap_id(&bot, from(c, "Sara", "sara"), "zz:1", "q-old").await;
        assert_eq!(answers(&log, "q-old").len(), 1);
    }

    #[tokio::test]
    async fn persian_digits_never_reach_the_chat_and_no_empty_keyboard_is_added() {
        let (bot, log) = bot().await;
        let c = 7912;
        // an admin's own text typed with Persian digits, and a button the same
        bot.send(
            c,
            "تخفیف ۲۰٪ تا ۱۴۰۵/۰۹/۰۵ برای ۱۲٫۵ گیگ",
            Some(ik(vec![vec![b("۵۰ گیگ | ۷۵,۰۰۰ ت", "buy")]])),
        )
        .await;
        let sent = log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .last()
            .map(|x| x.1.clone())
            .unwrap_or_default();
        assert!(
            sent["text"]
                .as_str()
                .unwrap_or("")
                .contains("تخفیف 20٪ تا 1405/09/05 برای 12.5 گیگ"),
            "{}",
            sent
        );
        assert_eq!(
            sent["reply_markup"]["inline_keyboard"][0][0]["text"],
            "50 گیگ | 75,000 ت"
        );
        bot.send(c, "سلام", None).await;
        let sent = log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .last()
            .map(|x| x.1.clone())
            .unwrap_or_default();
        assert!(
            sent.get("reply_markup").is_none_or(
                |r| !r.is_null() && r.get("inline_keyboard").is_none_or(|k| !k.is_null())
            ),
            "{}",
            sent
        );
        assert_eq!(
            fa_digits("V2Ray · ۲۰ گیگ · x86 · ۱۲٫۵"),
            "V2Ray · 20 گیگ · x86 · 12.5"
        );
    }

    /// 4.1: a running campaign: the price on the plan's page, the order that remembers it, the extra on delivery, one
    /// use a person, and a gift to every account with one message
    #[tokio::test]
    async fn a_campaign_from_the_plan_page_to_the_delivery() {
        let (bot, log) = bot().await;
        let db = bot.db();
        db.set("card_on", "1");
        db.set("card_number", "6037000011112222");
        let plan = db.with(|c| {
            c.execute("INSERT INTO plans(name,days,gb,toman,usd,conns,active,service) VALUES('m',30,10,100000,1,1,1,'vip')", []).unwrap();
            c.last_insert_rowid()
        });
        let buyer = 5101;
        let f = || from(buyer, "Sara", "sara");
        bot.touch(buyer, &f(), 0);
        db.exec(
            "UPDATE bot_users SET cfg_name='sara' WHERE tg_id=?1",
            &[&buyer],
        )
        .unwrap();
        for (kind, pct, gb) in [("discount", 25, 0.0), ("bonus", 0, 4.0)] {
            db.exec("INSERT INTO campaigns(occasion,title,kind,pct,gb,per_user,starts,ends,state,created) VALUES('yalda','شب یلدا',?1,?2,?3,1,?4,?5,'on',0)",
                &[&kind, &pct, &gb, &(now() - 10), &(now() + 9000)]).unwrap();
        }
        tap(&bot, f(), &format!("pl:{}", plan)).await;
        let page = last(&log, buyer);
        assert!(
            page.contains("75,000") && page.contains("شب یلدا") && page.contains("4 گیگ هدیه"),
            "{}",
            page
        );
        tap(&bot, f(), "pay:card").await;
        receipt(&bot, f()).await;
        let (oid, amount, deal, bonus): (i64, String, String, i64) = db.with(|c| {
            c.query_row(
                "SELECT id,amount,deal,bonus FROM orders WHERE tg_id=?1",
                [buyer],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap()
        });
        assert_eq!(
            (amount.as_str(), deal.as_str(), bonus),
            ("75000", "camp:1", 2)
        );
        tap(&bot, from(ADMIN, "Admin", "admin"), &format!("ap:{}", oid)).await;
        let u = db
            .users()
            .into_iter()
            .find(|u| u.tg_id == buyer)
            .expect("the account");
        assert_eq!(u.limit_gb, 14.0, "the plan's 10 GB and the campaign's 4");
        // once a person: the next purchase is at the plan's own price
        tap(&bot, f(), &format!("pl:{}", plan)).await;
        assert!(!last(&log, buyer).contains("75,000"));
        // a gift for every account: given and told once, however often the minute comes round
        db.exec("INSERT INTO campaigns(occasion,title,kind,gb,starts,ends,state,created) VALUES('yalda','هدیه',  'gift',5,?1,?2,'on',0)", &[&(now() - 10), &(now() + 9000)]).unwrap();
        for _ in 0..3 {
            crate::campaign::round(&bot.app, &bot).await;
        }
        assert_eq!(db.user(u.id).unwrap().limit_gb, 19.0);
        let told = log
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, v)| {
                m == "sendMessage"
                    && v["chat_id"] == buyer
                    && v["text"]
                        .as_str()
                        .unwrap_or("")
                        .contains("هدیه‌ی شما: <b>5 گیگ</b>")
            })
            .count();
        assert_eq!(told, 1);
    }

    #[tokio::test]
    async fn sales_discounts_orders_and_button_answers() {
        let (bot, log) = bot().await;
        let db = bot.db();
        db.set("card_on", "1");
        db.set("card_number", "6037000011112222");
        let plan = db.with(|c| {
            c.execute("INSERT INTO plans(name,days,gb,toman,usd,conns,active) VALUES('m',30,10,100000,1,1,1)", []).unwrap();
            c.last_insert_rowid()
        });
        let buyer = 5001;
        let f = || from(buyer, "Sara", "sara");
        bot.touch(buyer, &f(), 0);
        db.exec(
            "UPDATE bot_users SET cfg_name='sara' WHERE tg_id=?1",
            &[&buyer],
        )
        .unwrap();

        // every tap is answered exactly once: empty, or with the handler's own alert
        tap_id(&bot, f(), "home", "q1").await;
        assert_eq!(answers(&log, "q1"), vec![String::new()]);
        let done = order(&bot, buyer, plan, "new", 0, "done");
        tap_id(&bot, f(), &format!("chk:{}", done), "q2").await;
        assert_eq!(
            answers(&log, "q2"),
            vec!["این سفارش قبلاً فعال شده ✅".to_string()]
        );
        // an order that is gone (its account was deleted): the admin's approve says so
        tap_id(&bot, from(ADMIN, "Admin", "admin"), "ap:99999", "q3").await;
        assert_eq!(answers(&log, "q3").len(), 1);
        assert!(answers(&log, "q3")[0].contains("دیگر وجود ندارد"));

        // a one-use code: typed, paid once, then gone from the purchase (an old «card» button pays full price)
        db.exec(
            "INSERT INTO discounts(code,percent,uses_left) VALUES('OFF50',50,1)",
            &[],
        )
        .unwrap();
        tap(&bot, f(), &format!("pl:{}", plan)).await;
        tap(&bot, f(), "disc").await;
        say(&bot, f(), "off50").await;
        assert!(
            last(&log, buyer).contains("50,000"),
            "{}",
            last(&log, buyer)
        );
        tap(&bot, f(), "pay:card").await;
        receipt(&bot, f()).await;
        // 3.85: the receipt made the order: the purchase is over, an old «card» button starts nothing
        assert!(bot.pend.lock().unwrap().get(&buyer).is_none());
        let n = log.lock().unwrap().len();
        tap(&bot, f(), "pay:card").await;
        assert!(!log.lock().unwrap()[n..]
            .iter()
            .any(|(m, v)| m == "editMessageText" && v["chat_id"] == buyer));
        // the plan chosen again: the code was used, the full price
        tap(&bot, f(), &format!("pl:{}", plan)).await;
        tap(&bot, f(), "pay:card").await;
        assert!(
            last(&log, buyer).contains("100,000"),
            "{}",
            last(&log, buyer)
        );
        receipt(&bot, f()).await;
        let codes: Vec<String> = db.with(|c| {
            let mut s = c
                .prepare(
                    "SELECT discount FROM orders WHERE tg_id=?1 AND status='pending' ORDER BY id",
                )
                .unwrap();
            let v: Vec<String> = s
                .query_map([buyer], |r| r.get(0))
                .unwrap()
                .filter_map(|x| x.ok())
                .collect();
            v
        });
        assert_eq!(codes, vec!["OFF50".to_string(), String::new()]);
        // a code deleted after it was typed: the payment shows the price again without it
        db.exec(
            "INSERT INTO discounts(code,percent,uses_left) VALUES('GONE',20,5)",
            &[],
        )
        .unwrap();
        tap(&bot, f(), &format!("pl:{}", plan)).await;
        tap(&bot, f(), "disc").await;
        say(&bot, f(), "gone").await;
        db.exec("DELETE FROM discounts WHERE code='GONE'", &[])
            .unwrap();
        tap(&bot, f(), "pay:card").await;
        let l = log
            .lock()
            .unwrap()
            .iter()
            .rev()
            .filter(|(m, v)| m == "sendMessage" && v["chat_id"].as_i64() == Some(buyer))
            .take(2)
            .map(|(_, v)| v["text"].as_str().unwrap_or("").to_string())
            .collect::<Vec<_>>();
        assert!(
            l.iter().any(|t| t.contains("دیگر معتبر نیست"))
                && l.iter().any(|t| t.contains("100,000")),
            "{:?}",
            l
        );

        // closed sales: an old plan, renewal or payment button sells nothing
        db.set("sales_on", "0");
        bot.pend.lock().unwrap().clear();
        for d in [
            format!("pl:{}", plan),
            "pay:card".to_string(),
            "rnw:1".to_string(),
            "npc:trx".to_string(),
        ] {
            tap(&bot, f(), &d).await;
            assert_eq!(last(&log, buyer), SALES_CLOSED, "{}", d);
        }
        assert!(bot.pend.lock().unwrap().get(&buyer).is_none());
        db.set("sales_on", "1");

        // NOWPayments: a coin that is not offered is refused
        db.set("np_on", "1");
        db.set("np_key", "k");
        db.set("np_coins", "trx");
        tap(&bot, f(), &format!("pl:{}", plan)).await;
        tap(&bot, f(), "npc:<b>x</b>").await;
        assert!(
            last(&log, buyer).contains("این ارز"),
            "{}",
            last(&log, buyer)
        );

        // a paid order whose plan was deleted: kept as an error, both sides told
        let gone_plan = db.with(|c| {
            c.execute("INSERT INTO plans(name,days,gb,toman,usd,conns,active) VALUES('old',30,10,1000,0,1,1)", []).unwrap();
            c.last_insert_rowid()
        });
        let o = order(&bot, buyer, gone_plan, "new", 0, "approved");
        db.exec("DELETE FROM plans WHERE id=?1", &[&gone_plan])
            .unwrap();
        bot.fulfill(o).await;
        assert_eq!(bot.order(o).unwrap().6, "error");
        assert!(last(&log, buyer).contains("اشتراک شما را دستی می‌سازد"));
        assert!(last(&log, ADMIN).contains(&format!("#{}", o)));

        // a renewal of an account that is gone makes a new account and says so
        let o = order(&bot, buyer, plan, "renew", 0, "approved");
        bot.fulfill(o).await;
        assert!(
            last(&log, buyer).contains("خرید شما انجام شد"),
            "{}",
            last(&log, buyer)
        );

        // a referrer with no account yet keeps the reward for later
        let friend = 5002;
        bot.touch(friend, &from(friend, "Ali", "ali"), 5099);
        bot.reward_referrer(friend, 20.0).await;
        let r: i64 = db.with(|c| {
            c.query_row(
                "SELECT ref_rewarded FROM bot_users WHERE tg_id=?1",
                [friend],
                |r| r.get(0),
            )
            .unwrap()
        });
        assert_eq!(r, 1);
        // 5 GB and 3 days for the first purchase, and 10% of its 20 GB
        let bank: (f64, i64) = db.with(|c| {
            c.query_row(
                "SELECT ref_bank_gb, ref_bank_days FROM bot_users WHERE tg_id=5099",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        });
        assert_eq!(bank, (7.0, 7));

        // custom purchase plans are not the admin's plans, and have no on/off
        let custom = crate::shop::custom_plan(db, "vip", 25, 30, 1).unwrap_or_else(|_| {
            db.with(|c| {
                c.execute("INSERT INTO plans(name,days,gb,toman,usd,conns,active) VALUES('دلخواه',30,25,1,0,1,2)", []).unwrap();
                c.last_insert_rowid()
            })
        });
        tap(&bot, from(ADMIN, "Admin", "admin"), "a:plans").await;
        assert!(!buttons(&log, ADMIN)
            .iter()
            .any(|b| b.1 == format!("pv:{}", custom)));
        tap(
            &bot,
            from(ADMIN, "Admin", "admin"),
            &format!("pt:{}", custom),
        )
        .await;
        let a: i64 = db.with(|c| {
            c.query_row("SELECT active FROM plans WHERE id=?1", [custom], |r| {
                r.get(0)
            })
            .unwrap()
        });
        assert_eq!(a, 2);

        // a customer who writes again is not blocked any more
        db.exec("UPDATE bot_users SET blocked=1 WHERE tg_id=?1", &[&buyer])
            .unwrap();
        say(&bot, f(), "سلام").await;
        let bl: i64 = db.with(|c| {
            c.query_row(
                "SELECT blocked FROM bot_users WHERE tg_id=?1",
                [buyer],
                |r| r.get(0),
            )
            .unwrap()
        });
        assert_eq!(bl, 0);

        // gateway orders left unpaid expire; old started purchases are dropped
        let w = order(&bot, buyer, plan, "new", 0, "waiting");
        db.exec(
            "UPDATE orders SET method='zp', created=?1 WHERE id=?2",
            &[&(now() - 2 * 86400), &w],
        )
        .unwrap();
        let fresh = order(&bot, buyer, plan, "new", 0, "waiting");
        db.exec("UPDATE orders SET method='np' WHERE id=?1", &[&fresh])
            .unwrap();
        assert_eq!(bot.expire_waiting(now()), 1);
        assert_eq!(
            (bot.order(w).unwrap().6, bot.order(fresh).unwrap().6),
            ("expired".to_string(), "waiting".to_string())
        );
        bot.pend.lock().unwrap().clear();
        bot.pend.lock().unwrap().insert(
            1,
            Pending {
                at: now() - PEND_TTL - 1,
                ..Default::default()
            },
        );
        bot.pend.lock().unwrap().insert(2, Pending::default());
        bot.prune_pend(now());
        let keys: Vec<i64> = bot.pend.lock().unwrap().keys().copied().collect();
        assert_eq!(keys, vec![2]);
    }

    #[test]
    fn only_a_gone_chat_marks_a_customer_blocked() {
        assert!(gone_chat("Forbidden: bot was blocked by the user"));
        assert!(gone_chat("Bad Request: chat not found"));
        assert!(gone_chat("Forbidden: user is deactivated"));
        assert!(!gone_chat("Too Many Requests: retry after 5"));
        assert!(!gone_chat("error sending request for url"));
    }

    fn from(id: i64, first: &str, uname: &str) -> Value {
        json!({"id": id, "first_name": first, "username": uname})
    }

    async fn tap(bot: &Bot, f: Value, data: &str) {
        let chat = f["id"].clone();
        bot.on_callback(&json!({"id": "q", "from": f, "data": data, "message": {"message_id": 5, "chat": {"id": chat}}})).await;
    }

    /// A receipt photo sent to the bot
    async fn receipt(bot: &Bot, f: Value) {
        let chat = f["id"].clone();
        bot.on_message(&json!({"from": f, "chat": {"id": chat}, "photo": [{"file_id": "small"}, {"file_id": format!("receipt-{}", now())}]})).await;
    }

    async fn say(bot: &Bot, f: Value, text: &str) {
        let chat = f["id"].clone();
        bot.on_message(&json!({"from": f, "chat": {"id": chat}, "text": text}))
            .await;
    }

    /// The last text sent to / edited for this chat
    fn last(log: &Log, chat: i64) -> String {
        log.lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .rev()
            .find(|(m, v)| {
                (m == "sendMessage"
                    || m == "editMessageText"
                    || m == "sendPhoto"
                    || m == "editMessageCaption")
                    && v["chat_id"].as_i64() == Some(chat)
            })
            .map(|(_, v)| {
                v["text"]
                    .as_str()
                    .or(v["caption"].as_str())
                    .unwrap_or("")
                    .to_string()
            })
            .unwrap_or_default()
    }

    fn accounts(bot: &Bot, tg: i64) -> Vec<(i64, String, String)> {
        let mut v: Vec<_> = bot
            .db()
            .users_of_tg(tg)
            .into_iter()
            .map(|u| (u.id, u.username, u.notes))
            .collect();
        v.sort();
        v
    }

    /// The app's files come to the bot from an admin: arm64, armv7, Windows, each in its step; a file of the wrong
    /// kind is refused; each is kept by Telegram's id only and given to customers from there
    #[tokio::test]
    async fn an_admin_sends_the_app_files_to_the_bot() {
        let (bot, log) = bot().await;
        let a = || from(ADMIN, "Admin", "admin");
        tap(&bot, a(), "aup").await;
        assert!(last(&log, ADMIN).contains("arm64"), "{}", last(&log, ADMIN));
        let doc = |id: &str, name: &str| json!({"message_id": 50, "from": a(), "chat": {"id": ADMIN}, "document": {"file_id": id, "file_name": name, "file_size": 30_000_000}});
        // a picture or a .txt is not the app
        bot.on_message(&doc("X1", "notes.txt")).await;
        assert!(last(&log, ADMIN).contains("این فایل نیست"));
        bot.on_message(&doc("A64", "KankiVPN-1.36.0-arm64-v8a.apk"))
            .await;
        assert!(last(&log, ADMIN).contains("armv7"), "{}", last(&log, ADMIN));
        tap(&bot, a(), "askip").await;
        assert!(last(&log, ADMIN).contains("ویندوز"));
        bot.on_message(&doc("WIN", "KankiVPN-Setup-1.36.0.exe"))
            .await;
        let files = crate::apps::list(&bot.app);
        assert_eq!(
            files
                .iter()
                .map(|f| (f.abi.as_str(), f.tg.as_str(), f.tg_only))
                .collect::<Vec<_>>(),
            vec![("arm64-v8a", "A64", true), ("windows", "WIN", true)]
        );
        assert_eq!(files[0].version, "1.36.0");
        // nothing on the server, so no download link on the subscription page
        assert_eq!(crate::apps::sub_info(&bot.app, "x"), json!([]));
        // a customer gets them by Telegram's id: Android from the download menu, Windows from the Windows guide
        let tg = 8301;
        bot.touch(tg, &from(tg, "C", "c"), 0);
        tap(&bot, from(tg, "C", "c"), "apk:arm64-v8a").await;
        let sent = |id: &str| {
            log.lock().unwrap().iter().any(|(m, v)| {
                m == "sendDocument" && v["chat_id"].as_i64() == Some(tg) && v["document"] == id
            })
        };
        assert!(sent("A64"));
        let u = bot.create_account(tg, 10.0, 30, 1, "x").unwrap();
        assert!(bot.how_apps(&u, "w").contains(&"k"));
        tap(&bot, from(tg, "C", "c"), &format!("hw:{}:w:k", u.id)).await;
        assert!(
            buttons(&log, tg).iter().any(|b| b.1 == "apk:windows"),
            "{:?}",
            buttons(&log, tg)
        );
        tap(&bot, from(tg, "C", "c"), "apk:windows").await;
        assert!(sent("WIN"));
        // a newer file of one type takes the old one's place; the admin can delete one
        tap(&bot, a(), "aup").await;
        bot.on_message(&doc("A64b", "KankiVPN-1.37.0-arm64.apk"))
            .await;
        assert_eq!(
            crate::apps::get_file(&bot.app, "arm64-v8a").unwrap().tg,
            "A64b"
        );
        tap(&bot, a(), "adel:windows").await;
        assert!(crate::apps::get_file(&bot.app, "windows").is_none());
        // a customer cannot start it
        tap(&bot, from(tg, "C", "c"), "aup").await;
        bot.on_message(&json!({"message_id": 51, "from": from(tg, "C", "c"), "chat": {"id": tg}, "document": {"file_id": "EVIL", "file_name": "a.apk"}})).await;
        assert_eq!(
            crate::apps::get_file(&bot.app, "arm64-v8a").unwrap().tg,
            "A64b"
        );
    }

    fn deleted(log: &Log, chat: i64) -> Vec<i64> {
        log.lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(m, v)| m == "deleteMessage" && v["chat_id"].as_i64() == Some(chat))
            .filter_map(|(_, v)| v["message_id"].as_i64())
            .collect()
    }

    /// A purchase is one page: each step takes the place of the last, a typed answer is removed once read, the
    /// payment page goes when the service is delivered, and a message that delivered something is never removed
    #[tokio::test]
    async fn a_purchase_reads_as_one_page_and_a_delivery_stays() {
        let (bot, log) = bot().await;
        let db = bot.db();
        let tg = 8101;
        let f = || from(tg, "Sara", "sara");
        bot.touch(tg, &f(), 0);
        db.exec(
            "UPDATE bot_users SET cfg_name='sara1' WHERE tg_id=?1",
            &[&tg],
        )
        .unwrap();
        let plan = db.with(|c| { c.execute("INSERT INTO plans(name,days,gb,toman,usd,conns,active) VALUES('p20',30,20,100000,0,1,1)", []).unwrap(); c.last_insert_rowid() });
        // /start: the menu is a new message and the typed /start goes
        bot.on_message(
            &json!({"message_id": 40, "from": f(), "chat": {"id": tg}, "text": "/start"}),
        )
        .await;
        assert!(deleted(&log, tg).contains(&40));
        // the menu (message 7 of the fake Telegram) is the screen; «buy» edits it in place
        bot.on_callback(&json!({"id": "a", "from": f(), "data": "buy", "message": {"message_id": 7, "chat": {"id": tg}, "text": "menu"}})).await;
        bot.on_callback(&json!({"id": "b", "from": f(), "data": format!("pl:{}", plan), "message": {"message_id": 7, "chat": {"id": tg}, "text": "plans"}})).await;
        assert!(
            last(&log, tg).contains("حجم: <b>20 گیگ</b>"),
            "{}",
            last(&log, tg)
        );
        // a discount code typed: removed, and the plan page comes as the one new screen (the old one goes)
        db.exec(
            "INSERT INTO discounts(code,percent,uses_left) VALUES('OFF20',20,5)",
            &[],
        )
        .unwrap();
        bot.on_callback(&json!({"id": "c", "from": f(), "data": "disc", "message": {"message_id": 7, "chat": {"id": tg}, "text": "plan"}})).await;
        bot.on_message(
            &json!({"message_id": 41, "from": f(), "chat": {"id": tg}, "text": "off20"}),
        )
        .await;
        let d = deleted(&log, tg);
        assert!(d.contains(&41), "{:?}", d);
        assert!(
            last(&log, tg).contains("80,000 تومان")
                && last(&log, tg).contains("کد تخفیف: <b>\u{2066}20%\u{2069}</b>"),
            "{}",
            last(&log, tg)
        );
        // paid and delivered: the payment page is removed, the delivery stays as the last message
        let o = order(&bot, tg, plan, "new", 0, "approved");
        let before = deleted(&log, tg).len();
        bot.fulfill(o).await;
        assert!(deleted(&log, tg).len() > before);
        let t = last(&log, tg);
        assert!(
            t.contains("خرید شما") && t.contains("کد ورود") && !t.contains("لینک اشتراک"),
            "{}",
            t
        );
        // the menu from under the delivery is a new message; the delivery is not deleted by the next screens
        let n = deleted(&log, tg).len();
        bot.on_callback(&json!({"id": "d", "from": f(), "data": "home", "message": {"message_id": 7, "chat": {"id": tg}, "text": t}})).await;
        bot.on_callback(&json!({"id": "e", "from": f(), "data": "ref", "message": {"message_id": 7, "chat": {"id": tg}, "text": "menu"}})).await;
        assert_eq!(deleted(&log, tg).len(), n, "{:?}", deleted(&log, tg));
    }

    /// Invites: the friend gets a first-purchase discount, the inviter a gift on every purchase of the friend
    #[tokio::test]
    async fn invites_pay_on_every_purchase_and_the_friend_pays_less_once() {
        let (bot, log) = bot().await;
        let db = bot.db();
        let (host, friend) = (8201, 8202);
        bot.touch(host, &from(host, "Host", "host"), 0);
        let mine = bot.create_account(host, 50.0, 30, 1, "order #1").unwrap();
        db.exec(
            "UPDATE bot_users SET cfg_name='friend1' WHERE tg_id=?1",
            &[&friend],
        )
        .ok();
        // an unknown inviter is not taken; a known one is, once
        bot.on_message(&json!({"message_id": 1, "from": from(8203, "X", "x"), "chat": {"id": 8203}, "text": "/start ref_999999"})).await;
        let r: i64 = db.with(|c| {
            c.query_row("SELECT ref_by FROM bot_users WHERE tg_id=8203", [], |r| {
                r.get(0)
            })
            .unwrap()
        });
        assert_eq!(r, 0);
        bot.on_message(&json!({"message_id": 2, "from": from(friend, "Ali", "ali"), "chat": {"id": friend}, "text": format!("/start ref_{}", host)})).await;
        assert!(
            last(&log, host).contains("با لینک شما آمد"),
            "{}",
            last(&log, host)
        );
        // the friend's first purchase: 10% off
        let plan = db.with(|c| { c.execute("INSERT INTO plans(name,days,gb,toman,usd,conns,active) VALUES('p30',30,30,100000,0,1,1)", []).unwrap(); c.last_insert_rowid() });
        let p = bot.plan(plan).unwrap();
        let pe = Pending {
            plan,
            kind: "new".into(),
            ..Default::default()
        };
        assert_eq!(bot.price(friend, &p, &pe).0, 90_000);
        // a renewal never gets it; someone else neither
        assert_eq!(
            bot.price(
                friend,
                &p,
                &Pending {
                    plan,
                    kind: "renew".into(),
                    ..Default::default()
                }
            )
            .0,
            100_000
        );
        assert_eq!(bot.price(host, &p, &pe).0, 100_000);
        // bought: the inviter gets 5 GB + 3 days + 10% of 30 GB, the offer is used up
        let lim = db.user(mine.id).unwrap().limit_gb;
        let o = order(&bot, friend, plan, "new", 0, "approved");
        bot.fulfill(o).await;
        assert!((db.user(mine.id).unwrap().limit_gb - lim - 8.0).abs() < 1e-6);
        assert!(
            last(&log, host).contains("اولین خرید") && last(&log, host).contains("پاداش"),
            "{}",
            last(&log, host)
        );
        assert_eq!(bot.price(friend, &p, &pe).0, 100_000);
        // the next purchase (a renewal) gives 10% of its volume again, and nothing more
        let fu = db.users_of_tg(friend)[0].id;
        let o = order(&bot, friend, plan, "renew", fu, "approved");
        bot.fulfill(o).await;
        assert!((db.user(mine.id).unwrap().limit_gb - lim - 11.0).abs() < 1e-6);
        assert!(last(&log, host).contains("دوباره خرید کرد"));
        // the invite page shows it
        // Telegram's getMe gives no name here: with none saved, no broken link, only a retry note
        tap(&bot, from(host, "Host", "host"), "ref").await;
        let t = last(&log, host);
        assert!(
            !t.contains("t.me/") && t.contains("چند لحظه‌ی دیگر"),
            "{}",
            t
        );
        assert!(
            !buttons(&log, host).iter().any(|b| b.1.contains("t.me/")),
            "{:?}",
            buttons(&log, host)
        );
        // the name saved from an earlier getMe is used
        db.set("bot_username", "kanki_test_bot");
        tap(&bot, from(host, "Host", "host"), "ref").await;
        let t = last(&log, host);
        assert!(
            t.contains(&format!("https://t.me/kanki_test_bot?start=ref_{}", host)),
            "{}",
            t
        );
        assert!(
            t.contains("خریدار: <b>1</b>")
                && t.contains("پاداش گرفته‌شده: <b>11 گیگ</b>")
                && !t.contains("هدیه‌ی گرفته"),
            "{}",
            t
        );
        // the link always names the bot (never «https://t.me/?start=»), with a one-tap copy and a share button
        let bs = buttons(&log, host);
        assert!(
            bs.iter().any(|b| b.0.contains("ارسال برای دوستان"))
                && bs.iter().any(|b| b.0 == "📋 کپی لینک دعوت"
                    && b.1.starts_with("copy:https://t.me/")
                    && !b.1.contains("t.me/?")),
            "{:?}",
            bs
        );
        assert!(!t.contains("t.me/?start"), "{}", t);
        // a finished trial gets a two-day offer
        let tg = 8204;
        bot.touch(tg, &from(tg, "T", "t"), 0);
        let tr = bot.create_account(tg, 1.0, 1, 1, "trial").unwrap();
        db.exec(
            "UPDATE users SET expires_at=?1 WHERE id=?2",
            &[&(now() - 10), &tr.id],
        )
        .unwrap();
        bot.clean_trials().await;
        assert!(
            last(&log, tg).contains("تخفیف خرید") && last(&log, tg).contains("TEST15"),
            "{}",
            last(&log, tg)
        );
        assert_eq!(bot.price(tg, &p, &pe).0, 85_000);
    }

    fn order(bot: &Bot, tg: i64, plan: i64, kind: &str, target: i64, status: &str) -> i64 {
        bot.db().with(|c| {
            c.execute("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created) VALUES(?1,?2,?3,?4,'card','1',?5,'','',?6)",
                rusqlite::params![tg, plan, kind, target, status, now()]).unwrap();
            c.last_insert_rowid()
        })
    }

    fn claim_link(
        secret: &str,
        gid: i64,
        n: i64,
        tg: i64,
        gb: i64,
        days: i64,
        tag: &str,
    ) -> String {
        let payload = format!("{}.{}.{}.{}.{}.{}", gid, n, tg, gb, days, tag);
        format!(
            "/start c_{}_{}_{}_{}_{}_{}_{}",
            gid,
            n,
            tg,
            gb,
            days,
            tag,
            claim_sig(secret, &payload)
        )
    }

    #[tokio::test]
    async fn giveaway_prize_once_and_only_for_the_winner() {
        let (bot, log) = bot().await;
        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef";
        let link = claim_link(secret, 6, 1, 501, 5, 30, "ElClasico");
        // not configured yet
        say(&bot, from(501, "Ali", "ali"), &link).await;
        assert!(last(&log, 501).contains("هنوز شروع نشده"));
        assert!(accounts(&bot, 501).is_empty());
        // only an admin sets the key; too short is refused
        say(
            &bot,
            from(501, "Ali", "ali"),
            &format!("/claimkey {}", secret),
        )
        .await;
        assert_eq!(bot.db().get("giveaway_secret"), "");
        say(&bot, from(ADMIN, "Boss", "boss"), "/claimkey short").await;
        assert_eq!(bot.db().get("giveaway_secret"), "");
        say(
            &bot,
            from(ADMIN, "Boss", "boss"),
            &format!("/claimkey {}", secret),
        )
        .await;
        assert_eq!(bot.db().get("giveaway_secret"), secret);
        // someone else can't use the winner's link
        say(&bot, from(502, "Reza", "reza"), &link).await;
        assert!(last(&log, 502).contains("برای حساب دیگری است"));
        assert!(accounts(&bot, 502).is_empty());
        // the winner gets one account with the prize's volume and days
        say(&bot, from(501, "Ali", "ali"), &link).await;
        let acc = accounts(&bot, 501);
        assert_eq!(acc.len(), 1, "{:?}", acc);
        assert_eq!(acc[0].1, "ElClasicoW1");
        assert_eq!(acc[0].2, "giveaway ElClasico:6:1");
        let u = bot.db().user(acc[0].0).unwrap();
        assert_eq!(u.limit_gb, 5.0);
        assert!(u.expires_at > now() + 29 * 86400 && u.expires_at <= now() + 30 * 86400);
        // the same link again: nothing new
        say(&bot, from(501, "Ali", "ali"), &link).await;
        assert!(last(&log, 501).contains("قبلاً گرفته‌اید"));
        assert_eq!(accounts(&bot, 501).len(), 1);
        // a changed volume / user / padded number breaks the signature
        let forged = link.replace("_5_30_", "_50_30_");
        say(&bot, from(501, "Ali", "ali"), &forged).await;
        assert!(last(&log, 501).contains("معتبر نیست"));
        let padded = link.replace("c_6_1_", "c_06_1_");
        say(&bot, from(501, "Ali", "ali"), &padded).await;
        assert!(last(&log, 501).contains("معتبر نیست"));
        assert_eq!(accounts(&bot, 501).len(), 1);
        // the prediction prize (n = 0) is a separate prize
        say(
            &bot,
            from(501, "Ali", "ali"),
            &claim_link(secret, 6, 0, 501, 20, 30, "ElClasico"),
        )
        .await;
        let acc = accounts(&bot, 501);
        assert_eq!(acc.len(), 2);
        assert!(acc.iter().any(|a| a.1 == "ElClasicoP"));
    }

    #[test]
    fn claim_signature_matches_the_channel_bot() {
        // same input as lib/claim.js in the channel bot: HMAC-SHA256("secret", "kgw1:6.1.4002.5.30.ElClasico")
        // the exact link the channel bot makes for this winner (node: claimParam('secret-secret-secret', …))
        assert_eq!(
            claim_sig("secret-secret-secret", "6.1.4002.5.30.ElClasico"),
            "469fe127b8e46f504285"
        );
        let c = parse_claim(
            "6_1_4002_5_30_ElClasico_469fe127b8e46f504285",
            "secret-secret-secret",
        )
        .unwrap();
        assert_eq!(
            c,
            Claim {
                gid: 6,
                n: 1,
                tg: 4002,
                gb: 5,
                days: 30,
                tag: "ElClasico".into()
            }
        );
        assert_eq!(
            parse_claim(
                "6_1_4002_500_30_ElClasico_00000000000000000000",
                "secret-secret-secret"
            ),
            Err("bad")
        );
    }

    #[tokio::test]
    async fn sends_the_app_file() {
        let (bot, log) = bot().await;
        let u = from(500, "سارا", "");
        // no file uploaded: the app link of the settings
        bot.db().set("app_link", "https://example.com/app");
        tap(&bot, u.clone(), "app").await;
        assert!(last(&log, 500).contains("https://example.com/app"));
        // a file uploaded in the panel (sent before, so Telegram knows it by id)
        let dir = format!("{}/apps", bot.app.data_dir());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(format!("{}/arm64-v8a.apk", dir), b"apk").unwrap();
        bot.db().set(
            "app_files",
            r#"[{"abi":"arm64-v8a","version":"1.15.1","size":38200000,"tg":"FILE1"}]"#,
        );
        tap(&bot, u.clone(), "app").await;
        let text = last(&log, 500);
        assert!(
            text.contains("دانلود کانکی") && text.contains("1.15.1") && !text.contains("Kanki VPN"),
            "{}",
            text
        );
        let kb = log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .rev()
            .find(|(m, _)| m == "editMessageText")
            .map(|(_, v)| v["reply_markup"].to_string())
            .unwrap();
        assert!(
            kb.contains("apk:arm64-v8a") && kb.contains("38.2 مگابایت"),
            "{}",
            kb
        );
        tap(&bot, u.clone(), "apk:arm64-v8a").await;
        let sent = log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .rev()
            .find(|(m, _)| m == "sendDocument")
            .map(|(_, v)| v.clone())
            .unwrap();
        assert_eq!(sent["document"], "FILE1");
        assert!(
            sent["caption"]
                .as_str()
                .unwrap()
                .contains("کانکی وی‌پی‌ان \u{2066}1.15.1\u{2069}")
                && !sent["caption"].as_str().unwrap().contains("Kanki VPN"),
            "{}",
            sent
        );
        // the channel's "download the app" link opens the same menu right away
        say(&bot, from(501, "رضا", ""), "/start app").await;
        let m = log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .rev()
            .find(|(m, v)| m == "sendMessage" && v["chat_id"] == 501)
            .map(|(_, v)| v.clone())
            .unwrap();
        assert!(m["text"].as_str().unwrap().contains("📱 دانلود کانکی"));
        assert!(m["reply_markup"].to_string().contains("apk:arm64-v8a"));
    }

    #[tokio::test]
    async fn gift_for_everyone_and_for_one() {
        let (bot, log) = bot().await;
        let db = bot.db();
        let p = "wg";
        let a1 = db.create_user("ali", 10.0, 5, 1, p, "", "", 701).unwrap();
        let a2 = db.create_user("ali2", 0.0, 0, 1, p, "", "", 701).unwrap(); // unlimited: stays unlimited
        let tr = db
            .create_user("tst", 1.0, 1, 1, p, "", "trial", 702)
            .unwrap();
        let no_tg = db
            .create_user("panelonly", 20.0, 10, 1, p, "", "", 0)
            .unwrap();
        let old = db.create_user("gone", 5.0, 3, 1, p, "", "", 703).unwrap();
        db.exec(
            "UPDATE users SET expires_at=?1 WHERE id=?2",
            &[&(now() - 100), &old.id],
        )
        .unwrap();
        // over quota: the gift is counted from what was used
        db.exec(
            "UPDATE users SET used_bytes=?1 WHERE id=?2",
            &[&(12i64 << 30), &no_tg.id],
        )
        .unwrap();
        db.exec("UPDATE users SET limit_gb=10 WHERE id=?1", &[&no_tg.id])
            .unwrap();
        let adm = from(ADMIN, "admin", "");

        // a customer cannot open it
        tap(&bot, from(701, "Ali", ""), "a:gift").await;
        assert!(!last(&log, 701).contains("هدیه"));

        tap(&bot, adm.clone(), "a:gift").await;
        assert!(last(&log, ADMIN).contains("هدیه‌ی حجم و زمان"));
        tap(&bot, adm.clone(), "gf:all").await;
        say(&bot, adm.clone(), "دو 10").await;
        assert!(last(&log, ADMIN).contains("فرمت درست"));
        // Persian digits and a reason
        say(&bot, adm.clone(), "2 10 قطعی دیشب").await;
        let confirm = last(&log, ADMIN);
        assert!(
            confirm.contains("سرویس‌ها: <b>2</b>") && confirm.contains("<b>1</b> نفر"),
            "{}",
            confirm
        );
        assert_eq!(db.user(a1.id).unwrap().limit_gb, 10.0, "nothing before yes");

        tap(&bot, adm.clone(), "gfy").await;
        let u = db.user(a1.id).unwrap();
        assert_eq!(u.limit_gb, 20.0);
        assert!((u.expires_at - (a1.expires_at + 2 * 86400)).abs() <= 2);
        let u2 = db.user(a2.id).unwrap();
        assert_eq!((u2.limit_gb, u2.expires_at), (0.0, 0));
        assert_eq!(db.user(tr.id).unwrap().limit_gb, 1.0, "trials get nothing");
        assert_eq!(
            db.user(old.id).unwrap().limit_gb,
            5.0,
            "expired get nothing"
        );
        assert!((db.user(no_tg.id).unwrap().limit_gb - 22.0).abs() < 0.01);
        let msg = last(&log, 701);
        assert!(
            msg.contains("یک هدیه برای شما")
                && msg.contains("قطعی دیشب")
                && msg.contains("<b>ali</b>")
                && !msg.contains("ali2")
                && msg.contains("🎁 هدیه: <b>10 گیگ و 2 روز</b>"),
            "{}",
            msg
        );
        assert!(last(&log, ADMIN).contains("هدیه داده شد"));
        // the yes tapped twice gives nothing more
        tap(&bot, adm.clone(), "gfy").await;
        assert_eq!(db.user(a1.id).unwrap().limit_gb, 20.0);

        // one person: even an expired account comes back
        tap(&bot, adm.clone(), &format!("u:gft:{}", old.id)).await;
        say(&bot, adm.clone(), "3 0").await;
        let o = db.user(old.id).unwrap();
        assert!(
            o.active() && o.expires_at > now() + 2 * 86400,
            "{}",
            o.expires_at
        );
        assert!(last(&log, 703).contains("🎁 هدیه: <b>3 روز</b>"));
        assert!(last(&log, ADMIN).contains("پیام برای کاربر رفت"));
    }

    /// 4.2: «🎉 هدیه و کمپین»: what, how much, yes: every account in use gets it once and its owner hears of it; a second
    /// «yes» starts nothing; a customer cannot open or start it
    #[tokio::test]
    async fn the_admin_gives_everyone_a_gift_in_three_taps() {
        let (bot, log) = bot().await;
        let db = bot.db();
        let ali = db
            .create_user("ali", 10.0, 5, 1, "wg", "", "order #1", 701)
            .unwrap();
        let sara = db
            .create_user("sara", 20.0, 5, 1, "wg", "", "", 702)
            .unwrap();
        let trial = db
            .create_user("tst", 1.0, 1, 1, "wg", "", "trial", 703)
            .unwrap();
        for id in [701, 702, 703] {
            bot.touch(id, &from(id, "N", "n"), 0);
        }
        order(&bot, 701, 1, "new", ali.id, "done");
        let gb = |u: &User| db.user(u.id).unwrap().limit_gb;
        let adm = || from(ADMIN, "admin", "");
        for d in ["a:camp", "cq:g", "cq:g:5:0", "cq:g:5:0:go"] {
            tap(&bot, from(701, "Ali", ""), d).await;
        }
        assert_eq!((gb(&ali), gb(&sara)), (10.0, 20.0));
        tap(&bot, adm(), "a:camp").await;
        let t = last(&log, ADMIN);
        assert!(
            t.contains("اشتراک فعال: <b>2</b>") && t.contains("از خریدارها: <b>1</b>"),
            "{}",
            t
        );
        tap(&bot, adm(), "cq:g").await;
        assert!(buttons(&log, ADMIN).iter().any(|b| b.1 == "cq:g:5:0"));
        tap(&bot, adm(), "cq:g:5:0").await;
        let t = last(&log, ADMIN);
        assert!(
            t.contains("هدیه: <b>5 گیگ</b>") && t.contains("گیرنده: <b>2 اشتراک</b>"),
            "{}",
            t
        );
        assert_eq!(gb(&ali), 10.0, "nothing before yes");
        for _ in 0..2 {
            tap(&bot, adm(), "cq:g:5:0:go").await;
        }
        assert_eq!((gb(&ali), gb(&sara), gb(&trial)), (15.0, 25.0, 1.0));
        assert!(last(&log, ADMIN).contains("دوباره داده نمی‌شود"));
        let t = last(&log, 702);
        assert!(
            t.contains("هدیه‌ی شما: <b>5 گیگ</b>")
                && t.contains("<b>sara</b>")
                && t.contains("25 گیگ"),
            "{}",
            t
        );
        assert!(!last(&log, 703).contains("هدیه‌ی شما"));
        // only the buyers, an amount of one's own with days and some words
        tap(&bot, adm(), "cq:y:own").await;
        say(&bot, adm(), "2 3 ممنون که با ما هستید").await;
        assert!(last(&log, ADMIN).contains("ممنون که با ما هستید"));
        tap(&bot, adm(), "cq:y:2:3:go").await;
        assert_eq!((gb(&ali), gb(&sara)), (17.0, 25.0));
        assert!(
            last(&log, 701).contains("2 گیگ و 3 روز")
                && last(&log, 701).contains("ممنون که با ما هستید"),
            "{}",
            last(&log, 701)
        );
        // an amount that cannot be is refused
        tap(&bot, adm(), "cq:g:own").await;
        say(&bot, adm(), "سلام").await;
        assert!(last(&log, ADMIN).contains("قبول نشد"));
        tap(&bot, adm(), "cq:d:95:0:go").await;
        assert!(last(&log, ADMIN).contains("شروع نشد"));
        // a discount runs at once and the customers hear of it
        tap(&bot, adm(), "cq:d:20:0:go").await;
        assert!(last(&log, 703).contains("20%"), "{}", last(&log, 703));
        assert_eq!(crate::campaign::shown(&bot.app, now()).len(), 1);
    }

    #[tokio::test]
    async fn customer_journey() {
        let (bot, log) = bot().await;
        let plan = bot.db().with(|c| {
            c.execute("INSERT INTO plans(name,days,gb,toman,usd,conns,active) VALUES('m',30,10,100000,1,1,1)", []).unwrap();
            c.last_insert_rowid()
        });

        // A: a Telegram name with nothing usable (only emoji / fancy letters) is asked for a name first
        let a = from(100, "🌙✨ 𝓜𝓪𝓱", "");
        tap(&bot, a.clone(), "trial:v").await;
        assert!(
            last(&log, 100).contains("✏️ <b>نام اشتراک</b>"),
            "{}",
            last(&log, 100)
        );
        assert!(accounts(&bot, 100).is_empty());
        say(&bot, a.clone(), "ma tab!").await;
        assert!(last(&log, 100).contains("این نام قبول نشد"));
        say(&bot, a.clone(), "mahtab87").await;
        assert_eq!(
            accounts(&bot, 100),
            vec![(1, "mahtab87".into(), "trial".into())]
        );
        assert!(last(&log, 100).contains("mahtab87"));

        // B: asked too, with the English letters of the Telegram name as a one-tap answer; a taken name gets a number
        let bb = from(200, "Mahtab87 ✨", "");
        tap(&bot, bb.clone(), "trial:v").await;
        assert!(accounts(&bot, 200).is_empty());
        assert!(
            buttons(&log, 200)
                .iter()
                .any(|b| b.0 == "⏭ نام تلگرام: mahtab87" && b.1 == "cfgsk:trial"),
            "{:?}",
            buttons(&log, 200)
        );
        tap(&bot, bb.clone(), "cfgsk:trial").await;
        assert_eq!(
            accounts(&bot, 200),
            vec![(2, "mahtab872".into(), "trial".into())]
        );

        // one trial per person
        tap(&bot, a.clone(), "trial:v").await;
        assert!(last(&log, 100).contains("قبلاً تست خود را گرفته‌اید"));

        // A's trial ends: it is deleted and A is told; number 1 is free again
        bot.db()
            .exec("UPDATE users SET expires_at=?1 WHERE id=1", &[&(now() - 5)])
            .unwrap();
        bot.clean_trials().await;
        assert!(accounts(&bot, 100).is_empty());
        assert!(last(&log, 100).contains("تست رایگان شما تمام شد"));
        tap(&bot, a.clone(), "trial:v").await;
        assert!(
            last(&log, 100).contains("قبلاً تست خود را گرفته‌اید"),
            "a finished trial cannot be taken again"
        );

        // C buys: the account takes the freed number 1 and C's own name
        let c = from(300, "Erfan", "erfan_x");
        tap(&bot, c.clone(), "home").await;
        let o = order(&bot, 300, plan, "new", 0, "approved");
        bot.fulfill(o).await;
        assert_eq!(
            accounts(&bot, 300),
            vec![(1, "erfan".into(), format!("order #{}", o))]
        );

        // B is over the data limit but has a receipt waiting for approval: the trial is kept
        bot.db()
            .exec(
                "UPDATE users SET used_bytes=?1 WHERE id=2",
                &[&(20i64 << 30)],
            )
            .unwrap();
        let pending = order(&bot, 200, plan, "new", 0, "pending");
        bot.clean_trials().await;
        assert_eq!(accounts(&bot, 200).len(), 1);
        // the receipt is approved: B keeps the same account (same number and link), now a normal account
        bot.db()
            .exec(
                "UPDATE orders SET status='approved' WHERE id=?1",
                &[&pending],
            )
            .unwrap();
        bot.fulfill(pending).await;
        assert_eq!(
            accounts(&bot, 200),
            vec![(2, "mahtab872".into(), format!("order #{}", pending))]
        );
        bot.clean_trials().await;
        assert_eq!(
            accounts(&bot, 200).len(),
            1,
            "a bought account is never removed as a trial"
        );

        // only the admin renames an account (the owner asked: customers do not): rules and taken names are checked
        tap(&bot, bb.clone(), "ren:2").await;
        say(&bot, bb.clone(), "sara99").await;
        assert_eq!(accounts(&bot, 200)[0].1, "mahtab872");
        let adm = from(ADMIN, "Admin", "admin");
        tap(&bot, adm.clone(), "ren:2").await;
        assert!(last(&log, ADMIN).contains("نام فعلی"));
        say(&bot, adm.clone(), "ERFAN").await;
        assert!(last(&log, ADMIN).contains("قبلاً گرفته شده"));
        say(&bot, adm.clone(), "sara22").await;
        assert_eq!(accounts(&bot, 200)[0].1, "sara22");
        // nor anyone else
        tap(&bot, c.clone(), "ren:2").await;
        say(&bot, c.clone(), "hacked1").await;
        assert_eq!(accounts(&bot, 200)[0].1, "sara22");

        // a new buyer without a usable name is asked before the plans are shown
        let d = from(400, "علی", "");
        tap(&bot, d.clone(), "buy").await;
        assert!(last(&log, 400).contains("✏️ <b>نام اشتراک</b>"));
        say(&bot, d.clone(), "ali2").await;
        let o = order(&bot, 400, plan, "new", 0, "approved");
        bot.fulfill(o).await;
        assert_eq!(
            accounts(&bot, 400),
            vec![(3, "ali2".into(), format!("order #{}", o))]
        );
    }

    /// A paid order waiting for delivery: (order id, plan id) of a plan of `service`
    fn paid_order(
        bot: &Bot,
        buyer: i64,
        service: &str,
        kind: &str,
        target: i64,
        discount: &str,
    ) -> (i64, i64) {
        let db = bot.db();
        db.exec("INSERT INTO plans(name,days,gb,toman,usd,conns,active,service) VALUES(?1,30,20,100000,0,1,1,?2)", &[&format!("P{}{}", service, buyer), &service]).unwrap();
        let pid = db.with(|c| c.last_insert_rowid());
        db.exec("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created) VALUES(?1,?2,?3,?4,'card','100000','approved','r',?5,?6)",
            &[&buyer, &pid, &kind, &target, &discount, &now()]).unwrap();
        (db.with(|c| c.last_insert_rowid()), pid)
    }

    fn status(bot: &Bot, oid: i64) -> String {
        bot.db().with(|c| {
            c.query_row("SELECT status FROM orders WHERE id=?1", [oid], |r| r.get(0))
                .unwrap()
        })
    }

    /// 3.70: many deliveries of one order at the same moment make one account and take one use of its code
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn one_order_delivered_at_once_many_times_gives_one_account() {
        let (bot, _log) = bot().await;
        let db = bot.db();
        db.exec(
            "INSERT INTO discounts(code,percent,uses_left) VALUES('ONCE10',10,5)",
            &[],
        )
        .unwrap();
        let buyer = 7801;
        bot.touch(buyer, &from(buyer, "Reza", "reza"), 0);
        let (oid, _) = paid_order(&bot, buyer, "vip", "new", 0, "ONCE10");
        let mut tasks = vec![];
        for _ in 0..12 {
            let b = bot.clone();
            tasks.push(tokio::spawn(async move { b.fulfill(oid).await }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        assert_eq!(status(&bot, oid), "done");
        let acc = db.users_of_tg(buyer);
        assert_eq!(acc.len(), 1);
        // the 39-digit code of 3.69 and keyed credentials, delivered right to left
        assert_eq!(acc[0].code.len(), crate::db::CODE_DIGITS);
        assert!(acc[0].code.bytes().all(|c| c.is_ascii_digit()));
        let uses: i64 = db.with(|c| {
            c.query_row(
                "SELECT uses_left FROM discounts WHERE code='ONCE10'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        });
        assert_eq!(uses, 4);
        // a rejected order is never delivered, whoever calls
        let (rj, _) = paid_order(&bot, 7802, "vip", "new", 0, "");
        db.exec("UPDATE orders SET status='rejected' WHERE id=?1", &[&rj])
            .unwrap();
        bot.fulfill(rj).await;
        assert!(db.users_of_tg(7802).is_empty());
        assert_eq!(status(&bot, rj), "rejected");
    }

    /// 3.70: a delivery that fails half way leaves nothing behind (no account, no used code, no reward), the order
    /// is marked for the admins
    #[tokio::test]
    async fn a_failed_delivery_rolls_everything_back() {
        let (bot, log) = bot().await;
        let db = bot.db();
        db.exec(
            "INSERT INTO discounts(code,percent,uses_left) VALUES('ROLL10',10,3)",
            &[],
        )
        .unwrap();
        db.set("ref_gb", "5");
        let (inviter, buyer) = (7811, 7812);
        bot.touch(inviter, &from(inviter, "Ali", "ali"), 0);
        bot.touch(buyer, &from(buyer, "Sara", "sara"), inviter);
        db.exec(
            "UPDATE bot_users SET ref_bank_gb=3 WHERE tg_id=?1",
            &[&buyer],
        )
        .unwrap();
        // an upgrade of an account that is gone: fails after the order was claimed inside the transaction
        let (oid, pid) = paid_order(&bot, buyer, "vip", "upgrade", 424242, "ROLL10");
        db.exec(
            "UPDATE plans SET category='upgrade:424242', gb=0, days=0 WHERE id=?1",
            &[&pid],
        )
        .unwrap();
        bot.fulfill(oid).await;
        assert_eq!(status(&bot, oid), "error");
        assert!(db.users_of_tg(buyer).is_empty());
        let uses: i64 = db.with(|c| {
            c.query_row(
                "SELECT uses_left FROM discounts WHERE code='ROLL10'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        });
        assert_eq!(uses, 3);
        let (bank, rewarded): (f64, i64) = db.with(|c| {
            c.query_row(
                "SELECT ref_bank_gb, ref_rewarded FROM bot_users WHERE tg_id=?1",
                [buyer],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        });
        assert_eq!((bank, rewarded), (3.0, 0));
        assert!(log.lock().unwrap().iter().any(|(m, v)| m == "sendMessage"
            && v["chat_id"].as_i64() == Some(ADMIN)
            && v["text"].as_str().unwrap_or("").contains("خطا در سفارش")));
        // an upgrade plan bought as a NEW account (no end, no limit for the price of an upgrade): refused
        let (abuse, apid) = paid_order(&bot, buyer, "vip", "new", 0, "");
        db.exec(
            "UPDATE plans SET category='upgrade:1', gb=0, days=0 WHERE id=?1",
            &[&apid],
        )
        .unwrap();
        bot.fulfill(abuse).await;
        assert_eq!(status(&bot, abuse), "error");
        assert!(db.users_of_tg(buyer).is_empty());
    }

    /// 3.78: a BASIC account half way through goes up to VIP mid-cycle: the menu lists the higher plans with the
    /// credit computed here, the invoice shows price − credit = payable, the admin's approval gives the same account a
    /// fresh full period (no leftover days), and a second approval or a forged plan changes nothing
    #[tokio::test]
    async fn a_mid_cycle_upgrade_is_priced_here_paid_once_and_starts_a_fresh_period() {
        let (bot, log) = bot().await;
        let db = bot.db();
        kanki_plans_once(db);
        db.set("card_on", "1");
        db.set("card_number", "6037000011112222");
        db.set("sales_on", "1");
        let buyer = 7821;
        bot.touch(buyer, &from(buyer, "Mina", "mina"), 0);
        let plan_of = |svc: &str, gb: f64| -> i64 {
            db.with(|c| {
                c.query_row(
                    "SELECT id FROM plans WHERE active=1 AND service=?1 AND gb=?2",
                    rusqlite::params![svc, gb],
                    |r| r.get(0),
                )
                .unwrap()
            })
        };
        let (basic30, vip50, pro40) = (
            plan_of("basic", 30.0),
            plan_of("vip", 50.0),
            plan_of("pro", 40.0),
        );
        // a paid BASIC 30 GB / 30 days (90,000 by card), 15 days and 15 GB left
        db.exec("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created) VALUES(?1,?2,'new',0,'card','90000','done','r','',?3)", &[&buyer, &basic30, &(now() - 15 * 86400)]).unwrap();
        let first = db.with(|c| c.last_insert_rowid());
        let v = db
            .create_user(
                "mina1",
                30.0,
                15,
                1,
                "xray,hy2",
                "",
                &format!("order #{}", first),
                buyer,
            )
            .unwrap();
        db.exec(
            "UPDATE users SET used_bytes=?1, expires_at=?2 WHERE id=?3",
            &[&(15i64 << 30), &(now() + 15 * 86400 + 60), &v.id],
        )
        .unwrap();
        let v = db.user(v.id).unwrap();
        assert_eq!(v.tier(), crate::access::Tier::Basic);
        // the account message offers it; another customer's tap makes nothing
        assert!(bot
            .acct_kb(&v, vec![])
            .to_string()
            .contains(&format!("upg:{}", v.id)));
        tap(&bot, from(7822, "X", "x"), &format!("upg:{}", v.id)).await;
        tap(
            &bot,
            from(7822, "X", "x"),
            &format!("upq:{}:{}", v.id, vip50),
        )
        .await;
        let hidden = || {
            db.with(|c| {
                c.query_row(
                    "SELECT COUNT(*) FROM plans WHERE category LIKE ?1",
                    [format!("upgrade:{}:%", v.id)],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap()
            })
        };
        assert_eq!(hidden(), 0);
        // the menu: the PRO and VIP plans dearer than 90,000, each with its payable price (credit 35,000)
        tap(&bot, from(buyer, "Mina", "mina"), &format!("upg:{}", v.id)).await;
        let bs = buttons(&log, buyer);
        let ups: Vec<&(String, String, String)> =
            bs.iter().filter(|b| b.1.starts_with("upq:")).collect();
        assert_eq!(ups.len(), 8, "{:?}", ups);
        let vip_btn = ups
            .iter()
            .find(|b| b.1 == format!("upq:{}:{}", v.id, vip50))
            .unwrap();
        assert!(
            vip_btn.0.contains("👑 Kanki VPN") && vip_btn.0.ends_with("155,000 ت"),
            "{}",
            vip_btn.0
        );
        let pro_btn = ups
            .iter()
            .find(|b| b.1 == format!("upq:{}:{}", v.id, pro40))
            .unwrap();
        assert!(pro_btn.0.ends_with("105,000 ت"), "{}", pro_btn.0);
        assert!(!bs
            .iter()
            .any(|b| b.1 == format!("upq:{}:{}", v.id, basic30)));
        let menu = last(&log, buyer);
        assert!(
            menu.contains("ارتقا به سطح بالاتر") && !menu.chars().any(|c| ('۰'..='۹').contains(&c)),
            "{}",
            menu
        );
        // a forged target (its own tier) is refused and makes no plan
        tap(
            &bot,
            from(buyer, "Mina", "mina"),
            &format!("upq:{}:{}", v.id, basic30),
        )
        .await;
        assert_eq!(hidden(), 0);
        // the invoice: price, credit, payable, the fresh period; no discount code on top
        tap(
            &bot,
            from(buyer, "Mina", "mina"),
            &format!("upq:{}:{}", v.id, vip50),
        )
        .await;
        let (pid, toman, old, days, gb): (i64, i64, i64, i64, f64) = db.with(|c| {
            c.query_row(
                "SELECT id, toman, old_toman, days, gb FROM plans WHERE category=?1",
                [format!("upgrade:{}:{}", v.id, vip50)],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap()
        });
        assert_eq!((toman, old, days, gb), (155000, 190000, 30, 50.0));
        let inv = last(&log, buyer);
        for want in [
            "فاکتور ارتقا",
            "قیمت پلن: <b>190,000 تومان</b>",
            "\u{2066}-35,000 تومان\u{2069}",
            "قابل پرداخت: <b>155,000 تومان</b>",
            "دوره و حجم از نو شروع می‌شود",
            "▫️ سرویس: <b>👑 \u{2066}Kanki VPN\u{2069}</b>",
        ] {
            assert!(inv.contains(want), "{}: {}", want, inv);
        }
        assert!(!buttons(&log, buyer).iter().any(|b| b.1 == "disc"));
        tap(&bot, from(buyer, "Mina", "mina"), "pay:card").await;
        receipt(&bot, from(buyer, "Mina", "mina")).await;
        let oid: i64 = buttons(&log, ADMIN)
            .iter()
            .find(|b| b.1.starts_with("ap:"))
            .unwrap()
            .1[3..]
            .parse()
            .unwrap();
        let (kind, target, plan, amount): (String, i64, i64, String) = db.with(|c| {
            c.query_row(
                "SELECT kind,target,plan_id,amount FROM orders WHERE id=?1",
                [oid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap()
        });
        assert_eq!((kind.as_str(), target, plan), ("upgrade", v.id, pid));
        assert_eq!(amount.parse::<f64>().unwrap_or(0.0) as i64, 155000);
        tap(&bot, from(ADMIN, "Admin", "admin"), &format!("ap:{}", oid)).await;
        let u = db.user(v.id).unwrap();
        assert_eq!(db.users_of_tg(buyer).len(), 1);
        // the same account and code; VIP with every core; a fresh 30 days (not 15 + 30) and a fresh 50 GB with nothing used
        assert_eq!(
            (u.id, u.code.as_str(), u.tier(), u.protocols.as_str()),
            (
                v.id,
                v.code.as_str(),
                crate::access::Tier::Vip,
                "xray,hy2,awg,wg"
            )
        );
        assert_eq!((u.limit_gb, u.used_bytes, u.max_conn), (50.0, 0, 1));
        assert!(
            (u.expires_at - (now() + 30 * 86400)).abs() < 120,
            "{} vs {}",
            u.expires_at,
            now() + 30 * 86400
        );
        let done = last(&log, buyer);
        assert!(
            done.contains("ارتقای شما انجام شد") && done.contains("کد ورود اپلیکیشن"),
            "{}",
            done
        );
        // a second approval (a double tap) changes nothing
        tap(&bot, from(ADMIN, "Admin", "admin"), &format!("ap:{}", oid)).await;
        let again = db.user(v.id).unwrap();
        assert_eq!(
            (again.expires_at, again.limit_gb, again.tier_raw.as_str()),
            (u.expires_at, u.limit_gb, "vip")
        );
        // the next upgrade's base would be the VIP plan's list price, and VIP is not offered one
        assert!(!bot.acct_kb(&u, vec![]).to_string().contains("upg:"));
        assert!(crate::upgrade::quotes(db, &u, now()).is_err());
        assert!(db
            .immediate(|c| crate::upgrade::fulfil(
                c,
                u.id,
                crate::access::Tier::Vip,
                "",
                crate::upgrade::Fresh {
                    days: 30,
                    gb: 50.0,
                    users: 1
                },
                now()
            ))
            .is_err());
    }

    /// 3.70: a free trial asked many times at once (the bot and the mini app) gives one account
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_trial_asked_at_once_many_times_is_given_once() {
        let (bot, _log) = bot().await;
        let uid = 7831;
        bot.touch(uid, &from(uid, "Kia", "kia"), 0);
        let mut tasks = vec![];
        for _ in 0..10 {
            let b = bot.clone();
            tasks.push(tokio::spawn(async move { b.trial_ok(uid, uid, 0).await }));
        }
        let mut given = 0;
        for t in tasks {
            if t.await.unwrap() {
                given += 1;
            }
        }
        assert!(given <= 1);
        assert_eq!(bot.db().users_of_tg(uid).len(), 1);
        assert!(!bot.trial_open(uid));
    }

    /// 3.70: rejected receipts are told to the customer, and after two in a day no more receipts are taken
    #[tokio::test]
    async fn rejected_receipts_stop_more_fake_ones() {
        let (bot, log) = bot().await;
        let db = bot.db();
        db.set("card_on", "1");
        db.set("card_number", "6037000011112222");
        db.exec("INSERT INTO plans(name,days,gb,toman,usd,conns,active,service) VALUES('Rj',30,30,85000,0,1,1,'vip')", &[]).unwrap();
        let pid: i64 = db.with(|c| {
            c.query_row("SELECT id FROM plans WHERE name='Rj'", [], |r| r.get(0))
                .unwrap()
        });
        let buyer = 7841;
        bot.touch(buyer, &from(buyer, "Fake", "fake"), 0);
        db.exec(
            "UPDATE bot_users SET cfg_name='fake1' WHERE tg_id=?1",
            &[&buyer],
        )
        .unwrap();
        for i in 0..2 {
            tap(&bot, from(buyer, "Fake", "fake"), &format!("pl:{}", pid)).await;
            tap(&bot, from(buyer, "Fake", "fake"), "pay:card").await;
            receipt(&bot, from(buyer, "Fake", "fake")).await;
            let oid: i64 = buttons(&log, ADMIN)
                .iter()
                .rev()
                .find(|b| b.1.starts_with("rj:"))
                .unwrap()
                .1[3..]
                .parse()
                .unwrap();
            tap(&bot, from(ADMIN, "Admin", "admin"), &format!("rj:{}", oid)).await;
            assert_eq!(status(&bot, oid), "rejected");
            let t = last(&log, buyer);
            assert!(t.contains("رسید شما تأیید نشد"), "{}", t);
            assert_eq!(t.contains("24 ساعت"), i == 1, "{}", t);
            // an admin tapping approve after the rejection changes nothing
            tap_id(
                &bot,
                from(ADMIN, "Admin", "admin"),
                &format!("ap:{}", oid),
                &format!("late{}", i),
            )
            .await;
            assert_eq!(status(&bot, oid), "rejected");
        }
        let orders_before: i64 = db.with(|c| {
            c.query_row("SELECT COUNT(*) FROM orders WHERE tg_id=?1", [buyer], |r| {
                r.get(0)
            })
            .unwrap()
        });
        tap(&bot, from(buyer, "Fake", "fake"), &format!("pl:{}", pid)).await;
        tap(&bot, from(buyer, "Fake", "fake"), "pay:card").await;
        receipt(&bot, from(buyer, "Fake", "fake")).await;
        let orders_after: i64 = db.with(|c| {
            c.query_row("SELECT COUNT(*) FROM orders WHERE tg_id=?1", [buyer], |r| {
                r.get(0)
            })
            .unwrap()
        });
        assert_eq!(orders_before, orders_after);
        assert!(
            last(&log, buyer).contains("ارسال رسید بسته است"),
            "{}",
            last(&log, buyer)
        );
        assert!(db.users_of_tg(buyer).is_empty());
    }

    /// 3.70: no reward for inviting oneself or for an invite loop, and the reward is given once per purchase
    #[tokio::test]
    async fn referrals_never_loop() {
        let (bot, _log) = bot().await;
        let db = bot.db();
        db.set("ref_gb", "5");
        let (a, b2) = (7851, 7852);
        bot.touch(a, &from(a, "A", "a"), 0);
        bot.touch(b2, &from(b2, "B", "b"), a);
        // a loop made in the database (B invited A as well): neither side is rewarded
        db.exec("UPDATE bot_users SET ref_by=?1 WHERE tg_id=?2", &[&b2, &a])
            .unwrap();
        bot.reward_referrer(b2, 20.0).await;
        bot.reward_referrer(a, 20.0).await;
        let earned: f64 = db.with(|c| {
            c.query_row(
                "SELECT COALESCE(SUM(ref_earned_gb),0) FROM bot_users WHERE tg_id IN (?1,?2)",
                [a, b2],
                |r| r.get(0),
            )
            .unwrap()
        });
        assert_eq!(earned, 0.0);
        // oneself
        db.exec("UPDATE bot_users SET ref_by=tg_id WHERE tg_id=?1", &[&a])
            .unwrap();
        bot.reward_referrer(a, 20.0).await;
        let earned: f64 = db.with(|c| {
            c.query_row(
                "SELECT COALESCE(ref_earned_gb,0) FROM bot_users WHERE tg_id=?1",
                [a],
                |r| r.get(0),
            )
            .unwrap()
        });
        assert_eq!(earned, 0.0);
        // /start with one's own invite link stores nothing
        say(&bot, from(7853, "C", "c"), "/start ref_7853").await;
        let r: i64 = db.with(|c| {
            c.query_row("SELECT ref_by FROM bot_users WHERE tg_id=7853", [], |r| {
                r.get(0)
            })
            .unwrap()
        });
        assert_eq!(r, 0);
    }

    #[test]
    fn gateway_answers_map_to_one_state_each() {
        // NOWPayments: only this payment of this order, paid in full, pays
        let np = |st: &str, extra: Value| {
            let mut v = json!({"payment_id": 55, "order_id": "9", "payment_status": st, "actually_paid": 1.5, "pay_amount": 3, "pay_currency": "usdttrc20"});
            if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
                for (k, x) in e {
                    o.insert(k.clone(), x.clone());
                }
            }
            v
        };
        assert_eq!(
            np_state(&np("finished", json!({})), 9, "55"),
            GwState::Paid("55".into())
        );
        assert_eq!(
            np_state(&np("confirmed", json!({})), 9, "55"),
            GwState::Paid("55".into())
        );
        assert!(matches!(
            np_state(&np("partially_paid", json!({})), 9, "55"),
            GwState::Partial(_)
        ));
        for st in ["failed", "expired", "refunded"] {
            assert!(
                matches!(np_state(&np(st, json!({})), 9, "55"), GwState::Failed(_)),
                "{}",
                st
            );
        }
        assert_eq!(
            np_state(&np("waiting", json!({})), 9, "55"),
            GwState::Waiting
        );
        assert!(matches!(
            np_state(&np("finished", json!({"order_id": "10"})), 9, "55"),
            GwState::Error(_)
        ));
        assert!(matches!(
            np_state(&np("finished", json!({"payment_id": 56})), 9, "55"),
            GwState::Error(_)
        ));
        assert!(matches!(
            np_state(&np("weird", json!({})), 9, "55"),
            GwState::Error(_)
        ));
        // ZarinPal: 100 / 101 pay, -51 / -54 / -50 fail, anything else is decided later
        assert_eq!(
            zp_state(&json!({"data": {"code": 100, "ref_id": 201}, "errors": []})),
            GwState::Paid("201".into())
        );
        assert_eq!(
            zp_state(&json!({"data": {"code": 101, "ref_id": 201}})),
            GwState::Paid("201".into())
        );
        assert!(matches!(
            zp_state(&json!({"data": [], "errors": {"code": -51}})),
            GwState::Failed(_)
        ));
        assert!(matches!(
            zp_state(&json!({"data": [], "errors": {"code": -50}})),
            GwState::Failed(_)
        ));
        assert!(matches!(
            zp_state(&json!({"data": [], "errors": {"code": -54}})),
            GwState::Failed(_)
        ));
        assert!(matches!(
            zp_state(&json!({"data": [], "errors": {"code": -9}})),
            GwState::Error(_)
        ));
        assert!(matches!(zp_state(&json!({})), GwState::Error(_)));
        assert!(
            matches!(zp_state(&json!({"data": {"code": 100}})), GwState::Error(_)),
            "no reference: not paid"
        );
        // 3.85: an answer that does not name the payment or the order is not believed
        let mut bare = np("finished", json!({}));
        bare.as_object_mut().unwrap().remove("order_id");
        assert!(matches!(np_state(&bare, 9, "55"), GwState::Error(_)));
        let mut bare = np("finished", json!({}));
        bare.as_object_mut().unwrap().remove("payment_id");
        assert!(matches!(np_state(&bare, 9, "55"), GwState::Error(_)));
        assert!(matches!(
            np_state(&np("finished", json!({})), 9, ""),
            GwState::Error(_)
        ));
        assert_eq!(
            np_state(&np("finished", json!({"order_id": 9})), 9, "55"),
            GwState::Paid("55".into())
        );
    }
}

#[cfg(test)]
mod input_tests {
    use super::*;

    /// 3.85: what an admin types for a plan, an account or a code is a finite number in range, never a default
    #[test]
    fn typed_numbers_are_finite_and_in_range() {
        assert_eq!(bounded(" 30 ", 0.0, MAX_PLAN_DAYS), Some(30.0));
        for bad in ["NaN", "inf", "-1", "1e9", "abc", ""] {
            assert_eq!(bounded(bad, 0.0, MAX_PLAN_DAYS), None, "{}", bad);
        }
        use rusqlite::types::Value as V;
        assert_eq!(plan_field("days", "30"), Ok(("days", V::Integer(30))));
        assert!(
            plan_field("days", "1.5").is_err()
                && plan_field("days", "99999").is_err()
                && plan_field("conns", "0").is_err()
        );
        assert!(plan_field("gb", "NaN").is_err() && plan_field("gb", "-3").is_err());
        assert_eq!(plan_field("usd", "1.239"), Ok(("usd", V::Real(1.24))));
        assert_eq!(
            plan_field("category", "-"),
            Ok(("category", V::Text(String::new())))
        );
        assert!(plan_field("name", "-").is_err() && plan_field("name", &"x".repeat(81)).is_err());
        assert!(
            plan_field("active", "2").is_err(),
            "only the listed columns"
        );
    }

    #[test]
    fn a_download_link_is_a_plain_https_url() {
        assert_eq!(
            https_link(" https://example.com/k.apk "),
            Some("https://example.com/k.apk".into())
        );
        for bad in [
            "http://example.com/k.apk",
            "https://",
            "https:///x",
            "https://a b.com/",
            "https://x.com/\"\u{3e}",
            "https://user@evil.com/",
            "javascript:alert(1)",
        ] {
            assert_eq!(https_link(bad), None, "{}", bad);
        }
    }

    #[test]
    fn a_discount_code_is_checked() {
        assert_eq!(
            parse_discount(&["off20", "20", "5"]),
            Ok(("OFF20".to_string(), 20, 5))
        );
        assert!(
            parse_discount(&["X", "91", "5"]).is_err() && parse_discount(&["X", "0", "5"]).is_err()
        );
        assert!(
            parse_discount(&["X", "20", "0"]).is_err()
                && parse_discount(&["X", "20", "-1"]).is_err()
        );
        assert!(
            parse_discount(&["a b", "20", "1"]).is_err()
                && parse_discount(&["<b>", "20", "1"]).is_err()
        );
        assert!(
            parse_discount(&[&"A".repeat(25), "20", "1"]).is_err()
                && parse_discount(&["A", "20"]).is_err()
        );
    }
}
