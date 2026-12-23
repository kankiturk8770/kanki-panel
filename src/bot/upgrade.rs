//! 3.78: the mid-cycle upgrade (basic → pro / vip, pro → vip) with a trade-in credit, priced only here.
//!
//! The customer names an account and a listed plan of a higher tier; nothing the client sends is a price. The credit
//! is what is left of what the account was paid for, never more than half of the new plan:
//!
//!   time_ratio = clamp(remaining seconds / seconds of the paid period, 0, 1)
//!   data_ratio = time_ratio on an unlimited volume, else clamp(remaining bytes / the paid plan's volume, 0, 1)
//!   r          = min(time_ratio, data_ratio)                  (burning the volume first does not pay)
//!   credit     = 0 when fewer than 3 days are left or r < 10 %, else
//!                floor(base × r × factor / 5,000) × 5,000, at most floor(target × 50 % / 5,000) × 5,000
//!   payable    = target − credit
//!
//! `base` is what the account's last delivered order paid (its plan's list price, or less when less was paid; an
//! upgrade counts its target plan's list price, never more than what was paid for it plus the credit it got), else the
//! cheapest listed plan of the account's tier (a hand-made account). `factor` is the setting `upgrade_credit_pct`
//! (85 %). Only plans dearer than `base` are offered.
//!
//! 4.1: only what was paid for counts: gifts (the owner's, an invite's, a reminder's) are kept apart
//! (`users.gift_gb`, `gift_days`) and what is used is paid volume first; a purchase with a discount is worth what it
//! cost in every payment method (`orders.pct`).
//!
//! 3.85: an invoice keeps its quote for `QUOTE_TTL` and remembers what was left of the account; a payment started
//! after that, or after the account lost more than `QUOTE_DROP` of what was left, is refused (a fresh upgrade prices
//! it again). Invoice rows no purchase points at go after `PRUNE_AFTER`.
//!
//! The upgrade is paid as a hidden plan row (`active` 2, category `upgrade:<account>:<target plan>`) with the target's
//! tier, volume, days and users and the payable price (`old_toman` = the target's list price). Its delivery
//! (`fulfil`, inside the order's own transaction) raises the tier and its cores and starts a fresh period: the end
//! date is now + the plan's days, the volume the plan's GB with nothing used, the plan's users. The account keeps its
//! id, subscription code and credentials, so every link and file it has keeps working.

use crate::access::Tier;
use crate::db::{Db, User};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};

/// No credit with fewer days than this left
pub const MIN_DAYS: f64 = 3.0;
/// No credit under this part of the period / volume left
pub const MIN_RATIO: f64 = 0.10;
/// The credit is rounded down to this many toman
pub const STEP: i64 = 5000;
/// The credit never passes this part of the new plan's price
pub const CAP: f64 = 0.50;
/// The default trade-in factor (percent), setting `upgrade_credit_pct`
pub const DEFAULT_PCT: f64 = 85.0;
/// How long an invoice's credit holds
pub const QUOTE_TTL: i64 = 2 * 3600;
/// A drop of what is left of the account (its ratio) larger than this makes an invoice stale
pub const QUOTE_DROP: f64 = 0.05;
/// Hidden plan rows (active 2) no purchase points at go after this long
pub const PRUNE_AFTER: i64 = 3 * 86400;
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// What is left of the account and what it was paid for
#[derive(Clone, Debug, PartialEq)]
pub struct Basis {
    pub base_price: i64,
    pub time_ratio: f64,
    pub data_ratio: f64,
    pub ratio: f64,
    pub remaining_days: f64,
    pub factor: f64,
}

/// One offered upgrade
#[derive(Clone, Debug, PartialEq)]
pub struct Quote {
    pub plan_id: i64,
    pub tier: Tier,
    pub name: String,
    pub gb: f64,
    pub days: i64,
    pub users: i64,
    pub price: i64,
    pub credit: i64,
    pub payable: i64,
}

impl Quote {
    pub fn to_json(&self) -> Value {
        json!({
            "plan_id": self.plan_id, "tier": self.tier.as_str(), "tier_name": self.tier.badge(), "name": self.name,
            "gb": self.gb, "days": self.days, "users": self.users,
            "price": self.price, "credit": self.credit, "payable": self.payable,
        })
    }
}

/// The two ratios of what is left: (time, data), each in 0..=1. No end date: no time basis (0). No volume limit: the
/// data ratio is the time ratio. `plan_bytes` is the volume the account was paid for (0 = the account's own limit): a
/// renewal that carried unused volume over does not make the paid part look untouched.
pub fn ratios(
    remaining_secs: i64,
    total_secs: i64,
    limit_bytes: i64,
    used_bytes: i64,
    has_end: bool,
    plan_bytes: i64,
) -> (f64, f64) {
    let time = if !has_end || total_secs <= 0 {
        0.0
    } else {
        (remaining_secs as f64 / total_secs as f64).clamp(0.0, 1.0)
    };
    let paid = if plan_bytes > 0 {
        plan_bytes
    } else {
        limit_bytes
    };
    let data = if limit_bytes <= 0 || paid <= 0 {
        time
    } else {
        (limit_bytes.saturating_sub(used_bytes) as f64 / paid as f64).clamp(0.0, 1.0)
    };
    (time, data)
}

/// The trade-in credit of `b` against a plan of `target_price` toman (the formula at the top)
pub fn credit(b: &Basis, target_price: i64) -> i64 {
    if b.remaining_days < MIN_DAYS || b.ratio < MIN_RATIO || b.base_price <= 0 || target_price <= 0
    {
        return 0;
    }
    let raw = b.base_price as f64 * b.ratio * b.factor;
    let floored = ((raw / STEP as f64).floor() as i64) * STEP;
    let cap = (((target_price as f64 * CAP) / STEP as f64).floor() as i64) * STEP;
    floored.min(cap).max(0)
}

/// Why an account cannot be upgraded at all (None = it can)
pub fn refusal(u: &User) -> Option<&'static str> {
    if u.notes == "trial" || u.username.to_uppercase().ends_with("-TEST") {
        return Some("trial");
    }
    if u.tier().above().is_empty() {
        return Some("top");
    }
    if !u.active() {
        return Some("inactive");
    }
    None
}

/// The trade-in factor (0..=1) from the setting
fn factor(db: &Db) -> f64 {
    db.get("upgrade_credit_pct")
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite() && (0.0..=100.0).contains(x))
        .unwrap_or(DEFAULT_PCT)
        / 100.0
}

/// (price paid, days of that period, GB of its plan) of the account's last delivered purchase; None for a hand-made
/// account
fn last_paid(db: &Db, u: &User) -> Option<(i64, i64, f64)> {
    // the plan may have been deleted since: what the purchase kept of it counts then
    let o = |f: &str| crate::plans::was("o", f);
    // a renewal names its account, a new account carries «order #<id>» in its note
    let sql = format!(
        "SELECT COALESCE({},0), COALESCE({},0), COALESCE({},0), COALESCE({},''), COALESCE(o.amount,''), COALESCE({},0)
         FROM orders o LEFT JOIN plans p ON p.id=o.plan_id
         WHERE o.status='done' AND (p.id IS NOT NULL OR o.plan_was<>'') AND (o.target=?1 OR ('order #'||o.id)=?2)
         ORDER BY o.created DESC, o.id DESC LIMIT 1",
        o("toman"), o("old_toman"), o("days"), o("category"), o("gb")
    );
    db.with(|c| {
        c.query_row(&sql, rusqlite::params![u.id, u.notes], |r| {
            let (toman, old, cat): (i64, i64, String) = (r.get(0)?, r.get(1)?, r.get(3)?);
            let paid = r.get::<_, String>(4)?.trim().parse::<f64>().unwrap_or(0.0) as i64;
            Ok((worth(toman, old, &cat, paid), r.get(2)?, r.get(5)?))
        })
        .optional()
    })
    .unwrap_or_else(|e| {
        eprintln!("upgrade: the last purchase of {} not read: {}", u.id, e);
        None
    })
}

/// What a delivered order is worth: its plan's price, or less when less was paid. An upgrade's row holds the payable
/// price and its target's list price (`old`): it is worth that list price, never more than what was paid for it plus its
/// credit.
fn worth(toman: i64, old: i64, cat: &str, paid: i64) -> i64 {
    let paid = if paid > 0 { paid.min(toman) } else { toman };
    if cat.starts_with("upgrade:") && old > 0 {
        return old.min(paid + (old - toman).max(0));
    }
    paid
}

/// The cheapest listed plan of tier `t` (the base of a hand-made account); 0 when none is on sale
fn cheapest(db: &Db, t: Tier) -> i64 {
    db.with(|c| {
        c.query_row("SELECT COALESCE(MIN(toman),0) FROM plans WHERE active=1 AND toman>0 AND service=?1 AND COALESCE(category,'') NOT LIKE 'upgrade:%'",
            [t.as_str()], |r| r.get::<_, i64>(0)).unwrap_or(0)
    })
}

/// What account `u` is worth now (Err: it cannot be upgraded, with the reason of `refusal`)
pub fn basis(db: &Db, u: &User, now: i64) -> Result<Basis, String> {
    if let Some(why) = refusal(u) {
        return Err(why.into());
    }
    let (base_price, days, plan_gb) = last_paid(db, u)
        .filter(|x| x.0 > 0)
        .unwrap_or_else(|| (cheapest(db, u.tier()), 0, 0.0));
    let has_end = u.expires_at > 0;
    let remaining = (u.expires_at - now).max(0);
    let total = if days > 0 {
        days * 86400
    } else {
        (u.expires_at - u.created_at).max(remaining)
    };
    // what was given and is still there is not what was paid for
    let (gift_gb, gift_days): (f64, i64) = db
        .with(|c| {
            c.query_row(
                "SELECT gift_gb, gift_days FROM users WHERE id=?1",
                [u.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
        })
        .map_err(|e| e.to_string())?;
    let remaining = (remaining - gift_days.max(0) * 86400).max(0);
    let limit_bytes = (u.limit_gb.max(0.0) * GIB) as i64;
    let left = limit_bytes.saturating_sub(u.used_bytes).max(0);
    let given = ((gift_gb.max(0.0) * GIB) as i64).min(left);
    let plan_bytes = if plan_gb.is_finite() && plan_gb > 0.0 {
        (plan_gb * GIB) as i64
    } else {
        0
    };
    let (time_ratio, data_ratio) = ratios(
        remaining,
        total,
        limit_bytes - given,
        u.used_bytes,
        has_end,
        plan_bytes,
    );
    // only gifts are left of a limited volume
    let data_ratio = if limit_bytes > 0 && left == given {
        0.0
    } else {
        data_ratio
    };
    Ok(Basis {
        base_price,
        time_ratio,
        data_ratio,
        ratio: time_ratio.min(data_ratio),
        remaining_days: if has_end {
            remaining as f64 / 86400.0
        } else {
            0.0
        },
        factor: factor(db),
    })
}

/// The listed plans of the tiers above `u`'s that cost more than what it was paid for, each with its credit
pub fn quotes(db: &Db, u: &User, now: i64) -> Result<(Basis, Vec<Quote>), String> {
    let b = basis(db, u, now)?;
    let above: Vec<&str> = u.tier().above().iter().map(|t| t.as_str()).collect();
    let rows: Vec<(i64, String, f64, i64, i64, i64, String)> = db.with(|c| {
        let Ok(mut st) = c.prepare("SELECT id, COALESCE(name,''), COALESCE(gb,0), COALESCE(days,0), COALESCE(conns,1), COALESCE(toman,0), COALESCE(service,'vip')
            FROM plans WHERE active=1 AND toman>?1 AND days>0 AND COALESCE(category,'') NOT LIKE 'upgrade:%' ORDER BY toman, id") else { return vec![] };
        st.query_map([b.base_price], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))
            .map(|it| it.filter_map(|x| x.ok()).collect())
            .unwrap_or_default()
    });
    let mut out: Vec<Quote> = rows
        .into_iter()
        .filter(|r| above.contains(&crate::api::plan_service(&r.6).as_str()))
        .map(|(id, name, gb, days, users, price, svc)| {
            let c = credit(&b, price);
            Quote {
                plan_id: id,
                tier: Tier::of_service(&svc),
                name,
                gb,
                days,
                users: users.max(1),
                price,
                credit: c,
                payable: price - c,
            }
        })
        .collect();
    out.sort_by_key(|q| (std::cmp::Reverse(q.tier), q.price, q.plan_id));
    Ok((b, out))
}

/// The quote of one target plan (Err: not offered to this account)
pub fn quote(db: &Db, u: &User, plan_id: i64, now: i64) -> Result<Quote, String> {
    quotes(db, u, now)?
        .1
        .into_iter()
        .find(|q| q.plan_id == plan_id)
        .ok_or_else(|| "plan".to_string())
}

/// The hidden plan row an upgrade of `u` to plan `plan_id` is paid with (a fresh row each time, today's credit)
/// 3.85: with the quote's end (`QUOTE_TTL`) and what was left of the account (`still_good` checks both).
pub fn invoice(db: &Db, u: &User, plan_id: i64, now: i64) -> Result<(i64, Quote), String> {
    let b = basis(db, u, now)?;
    let q = quote(db, u, plan_id, now)?;
    let name = format!("ارتقا به {} · {}", q.tier.label(), u.username);
    let id = db.with(|c| {
        c.execute("INSERT INTO plans(name,days,gb,toman,conns,active,category,service,old_toman,made,quote_exp,quote_ratio) VALUES(?1,?2,?3,?4,?5,2,?6,?7,?8,?9,?10,?11)",
            rusqlite::params![name, q.days, q.gb, q.payable, q.users, format!("upgrade:{}:{}", u.id, q.plan_id), q.tier.as_str(), q.price, now, now + QUOTE_TTL, b.ratio])
            .map_err(|e| e.to_string())?;
        Ok::<i64, String>(c.last_insert_rowid())
    })?;
    Ok((id, q))
}

/// May a payment of upgrade invoice `pid` start now? Err when its quote ran out (`QUOTE_TTL`) or what is left of its
/// account dropped by more than `QUOTE_DROP` since it was priced (the credit would be too high): a fresh upgrade prices
/// it again. A plan that is not an upgrade invoice of 3.85 is always fine.
pub fn still_good(db: &Db, pid: i64, now: i64) -> Result<(), String> {
    let row: Option<(String, i64, f64)> = db.with(|c| c.query_row(
        "SELECT COALESCE(category,''), COALESCE(quote_exp,0), COALESCE(quote_ratio,0) FROM plans WHERE id=?1 AND active=2", [pid],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()).map_err(|e| e.to_string())?;
    let Some((cat, exp, ratio)) = row else {
        return Ok(());
    };
    let Some(uid) = target(&cat).filter(|_| fresh(&cat) && exp > 0) else {
        return Ok(());
    };
    if now > exp {
        return Err("expired".into());
    }
    let u = db.user(uid).ok_or("the account is gone")?;
    let b = basis(db, &u, now)?;
    if b.ratio + QUOTE_DROP < ratio {
        return Err("changed".into());
    }
    Ok(())
}

/// Hidden plan rows (custom purchases, upgrade invoices) no purchase points at and older than `PRUNE_AFTER`: removed.
/// Returns how many.
pub fn prune(db: &Db, now: i64) -> Result<usize, String> {
    db.immediate(|c| {
        c.execute(
            &format!(
                "DELETE FROM plans WHERE active=2 AND COALESCE(made,0)<?1 AND id NOT IN ({})",
                crate::db::PLANS_IN_USE
            ),
            [now - PRUNE_AFTER],
        )
        .map_err(|e| e.to_string())
    })
}

/// The account an upgrade plan is for (None for every other plan). `upgrade:<account>` (3.70–3.77, in place) and
/// `upgrade:<account>:<target plan>` (3.78, a fresh period) both read.
pub fn target(category: &str) -> Option<i64> {
    category
        .strip_prefix("upgrade:")?
        .split(':')
        .next()?
        .parse()
        .ok()
        .filter(|x: &i64| *x > 0)
}

/// Does an upgrade row start a fresh period (3.78) rather than only raise the tier in place (before)?
pub fn fresh(category: &str) -> bool {
    category
        .strip_prefix("upgrade:")
        .is_some_and(|r| r.split(':').count() == 2)
}

/// The fresh period an upgrade starts: the target plan's days, volume and users
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fresh {
    pub days: i64,
    pub gb: f64,
    pub users: i64,
}

/// The delivery of a paid upgrade, inside the order's transaction: tier `to` (strictly up from the account's), its
/// cores added to what the account has (`add`), and a fresh period `f` (now + its days, its GB with nothing used, its
/// users). Only from the tier read here: two deliveries at once change it once. A switched-off or trial account is
/// refused.
pub fn fulfil(
    c: &rusqlite::Connection,
    id: i64,
    to: Tier,
    add: &str,
    f: Fresh,
    now: i64,
) -> Result<User, String> {
    let Fresh { days, gb, users } = f;
    let u = crate::db::txn::user(c, id).ok_or("the account to upgrade is gone")?;
    // a trial or an account the admin switched off is never upgraded (whatever was paid, the admin decides)
    if !u.enabled || u.notes == "trial" {
        return Err("the account is a trial or switched off".into());
    }
    if !u.tier().upgrades_to(to) {
        return Err(format!(
            "an account of tier {} cannot be upgraded to {}",
            u.tier().as_str(),
            to.as_str()
        ));
    }
    if days <= 0 || days > 3650 || !(0.0..=100_000.0).contains(&gb) {
        return Err("the upgrade plan has no period".into());
    }
    let mut list: Vec<&str> = u
        .protocols
        .split(',')
        .map(|x| x.trim())
        .filter(|x| !x.is_empty())
        .collect();
    for p in add.split(',').map(|x| x.trim()).filter(|x| !x.is_empty()) {
        if !list.contains(&p) {
            list.push(p);
        }
    }
    // 3.82: the upgraded account is a strict account of its new tier
    let mut ps = to.strict_clamp(&list.join(","));
    if ps.is_empty() {
        ps = to.strict_protocols().join(",");
    }
    let n = c.execute(
        "UPDATE users SET tier=?1, protocols=?2, expires_at=?3, limit_gb=?4, used_bytes=0, max_conn=?5, warned=0, enabled=1, strict=1, gift_gb=0, gift_days=0 WHERE id=?6 AND tier=?7",
        rusqlite::params![to.as_str(), ps, now + days * 86400, gb, users.max(1), id, u.tier_raw],
    ).map_err(|e| e.to_string())?;
    if n != 1 {
        return Err("the account changed meanwhile".into());
    }
    crate::db::txn::user(c, id).ok_or_else(|| "not found".into())
}

#[cfg(test)]
#[path = "upgrade_tests.rs"]
mod tests;
