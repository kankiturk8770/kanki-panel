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
//! 4.1: only what was paid for counts: gifts (a campaign's volume and days, an invite's, a reminder's) are kept apart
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
    let note = u.notes.clone();
    // the plan may have been deleted since: what the purchase kept of it counts then
    let (o, a) = (
        |f: &str| crate::plans::was("o", f),
        |f: &str| crate::plans::was("a", f),
    );
    let bot_sql = format!(
        "SELECT COALESCE({},0), COALESCE({},0), COALESCE({},0), COALESCE({},''), COALESCE(o.method,''),
                COALESCE(o.amount,''), COALESCE(o.created,0), COALESCE({},0),
                COALESCE(NULLIF(o.pct,0), (SELECT d.percent FROM discounts d WHERE d.code=o.discount AND o.discount<>''), 0)
         FROM orders o LEFT JOIN plans p ON p.id=o.plan_id
         WHERE o.status='done' AND (p.id IS NOT NULL OR o.plan_was<>'') AND (o.target=?1 OR ('order #'||o.id)=?2)
         ORDER BY o.id DESC LIMIT 1",
        o("toman"), o("old_toman"), o("days"), o("category"), o("gb")
    );
    let app_sql = format!(
        "SELECT COALESCE({},0), COALESCE(a.toman,0), COALESCE({},0), COALESCE(a.paid_at,0), COALESCE({},0)
         FROM app_orders a LEFT JOIN plans p ON p.id=a.plan_id
         WHERE a.status='paid' AND (p.id IS NOT NULL OR a.plan_was<>'') AND a.user_id=?1 ORDER BY a.paid_at DESC LIMIT 1",
        a("toman"), a("days"), a("gb")
    );
    db.with(|c| -> rusqlite::Result<Option<(i64, i64, f64)>> {
        // a bot order: a renewal names its account, a new account carries «order #<id>» in its note
        #[allow(clippy::type_complexity)]
        let bot: Option<(i64, i64, i64, String, String, String, i64, f64, i64)> = c
            .query_row(&bot_sql, rusqlite::params![u.id, note], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            })
            .optional()?;
        // an order from the Kanki app (TON), paid in toman at the plan's price
        let app: Option<(i64, i64, i64, i64, f64)> = c
            .query_row(&app_sql, [u.id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .optional()?;
        let from_bot = bot.map(|(toman, old, days, cat, method, amount, at, gb, pct)| {
            (
                bot_price(toman, old, &cat, &method, &amount, pct),
                days,
                at,
                gb,
            )
        });
        let from_app = app.map(|(list, paid, days, at, gb)| {
            (if paid > 0 { list.min(paid) } else { list }, days, at, gb)
        });
        let pick = |x: (i64, i64, i64, f64)| (x.0, x.1, x.3);
        Ok(match (from_bot, from_app) {
            (Some(b), Some(a)) => Some(pick(if a.2 > b.2 { a } else { b })),
            (Some(b), None) => Some(pick(b)),
            (None, Some(a)) => Some(pick(a)),
            (None, None) => None,
        })
    })
    .ok()
    .flatten()
}

/// What a delivered bot order is worth: its plan's list price, or less when less was paid (card, bank gateway, TON and
/// Stars record toman; another method's amount is dollars: the plan's price less the order's discount `pct`). An upgrade's row holds the payable price and its
/// target's list price (`old`): it is worth that list price, never more than what was paid for it plus its credit.
fn bot_price(toman: i64, old: i64, cat: &str, method: &str, amount: &str, pct: i64) -> i64 {
    let paid = amount
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite() && *x > 0.0)
        .map(|x| x as i64);
    let in_toman = matches!(method, "card" | "zp" | "ton" | "stars");
    if cat.starts_with("upgrade:") && old > 0 {
        let credited = (old - toman).max(0);
        let paid_now = match paid {
            Some(x) if in_toman => x.min(toman),
            _ => toman,
        };
        return old.min(paid_now.saturating_add(credited));
    }
    match paid {
        Some(x) if in_toman => toman.min(x),
        _ => toman * (100 - pct.clamp(0, 100)) / 100,
    }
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
        c.execute("INSERT INTO plans(name,days,gb,toman,usd,conns,countries,active,category,service,old_toman,made,quote_exp,quote_ratio) VALUES(?1,?2,?3,?4,0,?5,0,2,?6,?7,?8,?9,?10,?11)",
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
mod tests {
    use super::*;

    fn b(base: i64, ratio: f64, days: f64) -> Basis {
        Basis {
            base_price: base,
            time_ratio: ratio,
            data_ratio: ratio,
            ratio,
            remaining_days: days,
            factor: 0.85,
        }
    }

    #[test]
    fn the_credit_is_floored_capped_and_zero_near_the_end() {
        // a basic 30 GB / 30 d at 90,000 half used, half the month left: 90,000 × 0.5 × 0.85 = 38,250 → 35,000
        assert_eq!(credit(&b(90_000, 0.5, 15.0), 270_000), 35_000);
        // the 5,000 floor: 39,999 → 35,000, 40,000 → 40,000
        let mut x = b(100_000, 0.47057, 14.0);
        x.factor = 0.85;
        assert_eq!(credit(&x, 1_000_000), 35_000);
        let y = Basis {
            factor: 1.0,
            ..b(100_000, 0.4, 12.0)
        };
        assert_eq!(credit(&y, 1_000_000), 40_000);
        // the cap: never more than half of the new plan, itself on the 5,000 step (190,000 × 50 % = 95,000)
        assert_eq!(credit(&b(680_000, 1.0, 80.0), 190_000), 95_000);
        assert_eq!(credit(&b(680_000, 1.0, 80.0), 199_999), 95_000);
        // fewer than 3 days, or less than 10 % left: no credit at all
        assert_eq!(credit(&b(370_000, 0.9, 2.99), 680_000), 0);
        assert_eq!(credit(&b(370_000, 0.0999, 40.0), 680_000), 0);
        assert!(credit(&b(370_000, 0.10, 3.0), 680_000) > 0);
        // nothing paid, nothing credited
        assert_eq!(credit(&b(0, 1.0, 30.0), 680_000), 0);
    }

    #[test]
    fn burning_the_volume_first_does_not_pay() {
        let gb = 1i64 << 30;
        // 28 of 30 days left but 29 of 30 GB used: the data ratio decides
        let (t, d) = ratios(28 * 86400, 30 * 86400, 30 * gb, 29 * gb, true, 0);
        assert!((t - 28.0 / 30.0).abs() < 1e-9 && (d - 1.0 / 30.0).abs() < 1e-9);
        assert!(t.min(d) < MIN_RATIO);
        // an unlimited volume: the time ratio counts twice
        assert_eq!(
            ratios(15 * 86400, 30 * 86400, 0, 999 * gb, true, 0),
            (0.5, 0.5)
        );
        // over the quota, past the end, a renewed period longer than the plan: clamped to 0..=1
        assert_eq!(
            ratios(-5, 30 * 86400, 10 * gb, 11 * gb, true, 0),
            (0.0, 0.0)
        );
        assert_eq!(
            ratios(60 * 86400, 30 * 86400, 10 * gb, 0, true, 0),
            (1.0, 1.0)
        );
        // no end date: no time basis, no credit
        assert_eq!(ratios(0, 0, 10 * gb, 0, false, 0).0, 0.0);
        // 3.85: the volume left against what was paid for, not against a limit that carried old volume over: a 30 GB
        // plan renewed onto 25 unused GB (limit 55) with 30 used has 25 of the paid 30 left, not 25 of 55
        assert!(
            (ratios(20 * 86400, 30 * 86400, 55 * gb, 30 * gb, true, 30 * gb).1 - 25.0 / 30.0).abs()
                < 1e-9
        );
        assert_eq!(
            ratios(20 * 86400, 30 * 86400, 55 * gb, 0, true, 30 * gb).1,
            1.0
        );
    }

    fn db() -> Db {
        let dir =
            std::env::temp_dir().join(format!("kanki-upg-test-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let d = Db::open(dir.join("kanki.db").to_str().unwrap());
        assert!(crate::shop::curated_once(&d));
        d
    }

    fn plan(d: &Db, svc: &str, gb: f64) -> i64 {
        d.with(|c| {
            c.query_row(
                "SELECT id FROM plans WHERE active=1 AND service=?1 AND gb=?2",
                rusqlite::params![svc, gb],
                |r| r.get(0),
            )
            .unwrap()
        })
    }

    /// An account bought with listed plan `pid` (a delivered card order of `paid` toman, made `ago` seconds back)
    #[allow(clippy::too_many_arguments)]
    fn bought(
        d: &Db,
        name: &str,
        protos: &str,
        pid: i64,
        paid: i64,
        left_days: f64,
        used_gb: f64,
        ago: i64,
    ) -> User {
        let now = crate::util::now();
        d.exec("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created) VALUES(9,?1,'new',0,'card',?2,'done','r','',?3)",
            &[&pid, &paid.to_string(), &(now - ago)]).unwrap();
        let oid = d.with(|c| c.last_insert_rowid());
        let (gb, days): (f64, i64) = d.with(|c| {
            c.query_row("SELECT gb, days FROM plans WHERE id=?1", [pid], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap()
        });
        let u = d
            .create_user(name, gb, days, 1, protos, "", &format!("order #{}", oid), 9)
            .unwrap();
        d.exec(
            "UPDATE users SET used_bytes=?1, expires_at=?2 WHERE id=?3",
            &[
                &((used_gb * 1073741824.0) as i64),
                &(now + (left_days * 86400.0) as i64),
                &u.id,
            ],
        )
        .unwrap();
        d.user(u.id).unwrap()
    }

    #[test]
    fn a_mid_cycle_upgrade_credits_what_is_left_and_never_more() {
        let d = db();
        let now = crate::util::now();
        let (b30, b200, p40, v50, v300) = (
            plan(&d, "basic", 30.0),
            plan(&d, "basic", 200.0),
            plan(&d, "pro", 40.0),
            plan(&d, "vip", 50.0),
            plan(&d, "vip", 300.0),
        );
        // normal: BASIC 90,000, half the month and half the volume left → 90,000 × 0.5 × 0.85 = 38,250 → 35,000
        let u = bought(&d, "half", "xray,hy2", b30, 90_000, 15.0, 15.0, 15 * 86400);
        let (bs, qs) = quotes(&d, &u, now).unwrap();
        assert_eq!((bs.base_price, (bs.ratio * 100.0).round()), (90_000, 50.0));
        let q = qs.iter().find(|q| q.plan_id == v50).unwrap();
        assert_eq!(
            (q.price, q.credit, q.payable, q.tier),
            (190_000, 35_000, 155_000, Tier::Vip)
        );
        // only higher tiers, only dearer than what was paid; VIP first
        assert!(qs.iter().all(|q| q.tier > Tier::Basic && q.price > 90_000));
        assert_eq!(qs.len(), 8);
        assert_eq!(qs[0].tier, Tier::Vip);
        assert!(quote(&d, &u, b30, now).is_err() && quote(&d, &u, b200, now).is_err());
        // fast volume burn: 28 of 30 days left but 29 of 30 GB used → the data ratio (3 %) decides: no credit
        let burn = bought(&d, "burn", "xray,hy2", b30, 90_000, 28.0, 29.0, 2 * 86400);
        let q = quote(&d, &burn, v50, now).unwrap();
        assert_eq!((q.credit, q.payable), (0, 190_000));
        // under 3 days left: no credit, even with the whole volume left
        let late = bought(&d, "late", "xray,hy2", b30, 90_000, 2.5, 0.0, 27 * 86400);
        assert_eq!(quote(&d, &late, v50, now).unwrap().credit, 0);
        // a fresh BASIC 200 GB (370,000): the cheaper PRO 40 GB is not offered; VIP 300 GB gets 314,500 → 310,000
        let big = bought(&d, "big", "xray,hy2", b200, 370_000, 90.0, 0.0, 0);
        assert!(quote(&d, &big, p40, now).is_err());
        assert_eq!(quote(&d, &big, v300, now).unwrap().credit, 310_000);
        // the 50 % cap: a fresh PRO 250 GB (520,000 × 0.85 = 442,000) up to VIP 300 GB (680,000): at most 340,000
        let p250 = plan(&d, "pro", 250.0);
        let top = bought(&d, "top", "xray,hy2,awg,wg", p250, 520_000, 90.0, 0.0, 0);
        let q = quote(&d, &top, v300, now).unwrap();
        assert_eq!((q.credit, q.payable), (340_000, 340_000));
        assert!(quote(&d, &top, v50, now).is_err());
        // a smaller trade-in factor from the panel's settings
        d.set("upgrade_credit_pct", "50");
        assert_eq!(quote(&d, &u, v50, now).unwrap().credit, 20_000);
        d.set("upgrade_credit_pct", "85");
        // a discount paid less: the credit follows what was paid (60,000), not the list price
        let cheap = bought(&d, "cheap", "xray,hy2", b30, 60_000, 15.0, 15.0, 15 * 86400);
        assert_eq!(quote(&d, &cheap, v50, now).unwrap().credit, 25_000);
    }

    #[test]
    fn no_upgrade_for_vip_a_trial_or_an_ended_account_and_a_hand_made_one_is_valued_low() {
        let d = db();
        let now = crate::util::now();
        let v50 = plan(&d, "vip", 50.0);
        let vip = d
            .create_user("vipu", 50.0, 30, 1, "xray,hy2,awg,wg", "", "", 9)
            .unwrap();
        d.exec("UPDATE users SET tier='vip' WHERE id=?1", &[&vip.id])
            .unwrap();
        let vip = d.user(vip.id).unwrap();
        assert_eq!(quotes(&d, &vip, now).unwrap_err(), "top");
        let trial = d
            .create_user("trialu", 1.0, 1, 1, "xray,hy2", "", "trial", 9)
            .unwrap();
        assert_eq!(quotes(&d, &trial, now).unwrap_err(), "trial");
        let ended = d
            .create_user("endedu", 10.0, 30, 1, "xray,hy2", "", "", 9)
            .unwrap();
        d.exec(
            "UPDATE users SET expires_at=?1 WHERE id=?2",
            &[&(now - 10), &ended.id],
        )
        .unwrap();
        assert_eq!(
            quotes(&d, &d.user(ended.id).unwrap(), now).unwrap_err(),
            "inactive"
        );
        let off = d
            .create_user("offu", 10.0, 30, 1, "xray,hy2", "", "", 9)
            .unwrap();
        d.exec("UPDATE users SET enabled=0 WHERE id=?1", &[&off.id])
            .unwrap();
        assert_eq!(
            quotes(&d, &d.user(off.id).unwrap(), now).unwrap_err(),
            "inactive"
        );
        assert!(invoice(&d, &vip, v50, now).is_err());
        // a PRO account made by hand: its base is the cheapest PRO plan (140,000); only VIP plans dearer than that
        let pro = d
            .create_user("prou", 40.0, 30, 1, "xray,hy2,awg,wg", "", "", 9)
            .unwrap();
        let (bs, qs) = quotes(&d, &pro, now).unwrap();
        assert_eq!(bs.base_price, 140_000);
        assert!(qs.iter().all(|q| q.tier == Tier::Vip && q.price > 140_000) && qs.len() == 4);
    }

    #[test]
    fn the_fulfilment_resets_the_period_once_and_rolls_back_with_the_order() {
        let d = db();
        let now = crate::util::now();
        let (b30, v50) = (plan(&d, "basic", 30.0), plan(&d, "vip", 50.0));
        let u = bought(&d, "fresh", "xray,hy2", b30, 90_000, 20.0, 5.0, 10 * 86400);
        let (hid, q) = invoice(&d, &u, v50, now).unwrap();
        let (cat, svc, toman, old): (String, String, i64, i64) = d.with(|c| {
            c.query_row(
                "SELECT category, service, toman, old_toman FROM plans WHERE id=?1",
                [hid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap()
        });
        assert_eq!(
            (cat, svc.as_str(), toman, old),
            (
                format!("upgrade:{}:{}", u.id, v50),
                "vip",
                q.payable,
                190_000
            )
        );
        // two deliveries at once: the first raises the tier, the second finds it changed
        let add = d.service_protocols("vip");
        let a = d
            .immediate(|c| {
                fulfil(
                    c,
                    u.id,
                    Tier::Vip,
                    &add,
                    Fresh {
                        days: 30,
                        gb: 50.0,
                        users: 1,
                    },
                    now,
                )
            })
            .unwrap();
        assert!(d
            .immediate(|c| fulfil(
                c,
                u.id,
                Tier::Vip,
                &add,
                Fresh {
                    days: 30,
                    gb: 50.0,
                    users: 1
                },
                now
            ))
            .is_err());
        // a fresh full period: now + 30 days (the 20 days left are not added), 50 GB with nothing used, same code
        assert_eq!(
            (
                a.expires_at,
                a.limit_gb,
                a.used_bytes,
                a.code.as_str(),
                a.tier()
            ),
            (now + 30 * 86400, 50.0, 0, u.code.as_str(), Tier::Vip)
        );
        assert_eq!(a.protocols, "xray,hy2,awg,wg");
        // a downgrade or a plan without a period is refused
        let p = bought(&d, "pro2", "xray,hy2,awg,wg", b30, 90_000, 10.0, 0.0, 0);
        assert!(d
            .immediate(|c| fulfil(
                c,
                p.id,
                Tier::Basic,
                "",
                Fresh {
                    days: 30,
                    gb: 10.0,
                    users: 1
                },
                now
            ))
            .is_err());
        assert!(d
            .immediate(|c| fulfil(
                c,
                p.id,
                Tier::Vip,
                &add,
                Fresh {
                    days: 0,
                    gb: 10.0,
                    users: 1
                },
                now
            ))
            .is_err());
        // a failure after the order was claimed rolls everything back: the order stays open, the account as it was
        d.exec("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created) VALUES(9,?1,'upgrade',?2,'card','1','pending','r','',0)", &[&hid, &p.id]).unwrap();
        let oid = d.with(|c| c.last_insert_rowid());
        let r = d.immediate(|c| {
            c.execute(
                "UPDATE orders SET status='done' WHERE id=?1 AND status='pending'",
                [oid],
            )
            .map_err(|e| e.to_string())?;
            fulfil(
                c,
                p.id,
                Tier::Basic,
                "",
                Fresh {
                    days: 30,
                    gb: 10.0,
                    users: 1,
                },
                now,
            )
        });
        assert!(r.is_err());
        let st: String = d.with(|c| {
            c.query_row("SELECT status FROM orders WHERE id=?1", [oid], |r| r.get(0))
                .unwrap()
        });
        assert_eq!(st, "pending");
        assert_eq!(d.user(p.id).unwrap().tier(), Tier::Pro);
        // a switched-off account is never upgraded by a delivery
        let off = bought(&d, "offup", "xray,hy2", b30, 90_000, 20.0, 5.0, 10 * 86400);
        d.exec("UPDATE users SET enabled=0 WHERE id=?1", &[&off.id])
            .unwrap();
        assert!(d
            .immediate(|c| fulfil(
                c,
                off.id,
                Tier::Vip,
                "",
                Fresh {
                    days: 30,
                    gb: 50.0,
                    users: 1
                },
                now
            ))
            .is_err());
    }

    /// 3.85: an invoice holds its credit for `QUOTE_TTL` and while the account keeps what it had; afterwards a payment
    /// is refused (a fresh upgrade prices it again). Unreferenced invoice rows go after `PRUNE_AFTER`.
    #[test]
    fn a_stale_invoice_is_refused_and_old_rows_go() {
        let d = db();
        let now = crate::util::now();
        let (b30, v50) = (plan(&d, "basic", 30.0), plan(&d, "vip", 50.0));
        let u = bought(&d, "stale", "xray,hy2", b30, 90_000, 15.0, 10.0, 15 * 86400);
        let (pid, q) = invoice(&d, &u, v50, now).unwrap();
        assert!(q.credit > 0);
        assert_eq!(still_good(&d, pid, now + 60), Ok(()));
        assert_eq!(
            still_good(&d, pid, now + QUOTE_TTL + 1),
            Err("expired".into())
        );
        // the volume burnt after the quote: the credit it was priced at is no longer there
        d.exec(
            "UPDATE users SET used_bytes=used_bytes+?1 WHERE id=?2",
            &[&(15i64 << 30), &u.id],
        )
        .unwrap();
        assert_eq!(still_good(&d, pid, now + 60), Err("changed".into()));
        // a listed plan is never stale
        assert_eq!(still_good(&d, v50, now + QUOTE_TTL * 10), Ok(()));
        // invoice rows: kept while young; an old one goes unless an order points at it
        assert_eq!(prune(&d, now).unwrap(), 0);
        let (spare, _) = invoice(&d, &u, v50, now).unwrap();
        d.exec(
            "UPDATE plans SET made=?1 WHERE active=2",
            &[&(now - PRUNE_AFTER - 10)],
        )
        .unwrap();
        d.exec("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created) VALUES(9,?1,'upgrade',?2,'card','1','pending','','',?3)",
            &[&pid, &u.id, &now]).unwrap();
        assert_eq!(prune(&d, now).unwrap(), 1);
        let gone: i64 = d.with(|c| {
            c.query_row("SELECT COUNT(*) FROM plans WHERE id=?1", [spare], |r| {
                r.get(0)
            })
            .unwrap()
        });
        assert_eq!(gone, 0);
        let left: i64 = d.with(|c| {
            c.query_row("SELECT COUNT(*) FROM plans WHERE id=?1", [pid], |r| {
                r.get(0)
            })
            .unwrap()
        });
        assert_eq!(left, 1, "the row an order points at stays");
    }

    /// 3.85: a prior upgrade is worth its target's list price only up to what was paid for it plus its credit
    #[test]
    fn a_prior_upgrade_is_worth_what_was_paid_plus_its_credit() {
        // list 270,000, payable 200,000 (credit 70,000), paid 200,000 by card: 270,000
        assert_eq!(
            super::bot_price(200_000, 270_000, "upgrade:5:9", "card", "200000", 0),
            270_000
        );
        // a discount paid only 150,000 of the 200,000: 150,000 + 70,000
        assert_eq!(
            super::bot_price(200_000, 270_000, "upgrade:5:9", "card", "150000", 0),
            220_000
        );
        // an amount that is not toman (NOWPayments): the payable price counts
        assert_eq!(
            super::bot_price(200_000, 270_000, "upgrade:5:9", "np", "5.2", 0),
            270_000
        );
        // a plain plan: the list price, or less when less was paid in toman
        assert_eq!(super::bot_price(90_000, 0, "", "card", "60000", 0), 60_000);
        assert_eq!(super::bot_price(90_000, 0, "", "np", "2", 0), 90_000);
        // 4.1: paid in dollars with a discount: worth what it cost, not the list price
        assert_eq!(super::bot_price(90_000, 0, "", "np", "1", 50), 45_000);
    }

    /// 4.1: a campaign's volume and days (or an invite's) are not turned into money: what is used is paid volume first,
    /// and a renewal carries only the part of a gift that is still there
    #[test]
    fn gifts_are_never_a_part_of_the_credit() {
        let d = db();
        let now = crate::util::now();
        let (b30, v50) = (plan(&d, "basic", 30.0), plan(&d, "vip", 50.0));
        // half the month and half the volume used: 35,000, as without a gift
        let u = bought(&d, "half", "xray,hy2", b30, 90_000, 15.0, 15.0, 15 * 86400);
        assert_eq!(quote(&d, &u, v50, now).unwrap().credit, 35_000);
        assert!(d.gift(u.id, 15, 30.0).unwrap());
        let u = d.user(u.id).unwrap();
        assert_eq!(u.limit_gb, 60.0);
        assert_eq!(quote(&d, &u, v50, now).unwrap().credit, 35_000);
        // the whole paid volume used, only the gift is left: nothing
        d.exec(
            "UPDATE users SET used_bytes=?1 WHERE id=?2",
            &[&(30i64 << 30), &u.id],
        )
        .unwrap();
        let u = d.user(u.id).unwrap();
        let (bs, _) = quotes(&d, &u, now).unwrap();
        assert_eq!(bs.data_ratio, 0.0);
        assert_eq!(quote(&d, &u, v50, now).unwrap().credit, 0);
        // renewed: the 30 GB of gift that are left stay a gift beside the new plan's 30
        d.renew_plan(u.id, 30, 30.0).unwrap();
        let left: (f64, i64) = d.with(|c| {
            c.query_row(
                "SELECT gift_gb, gift_days FROM users WHERE id=?1",
                [u.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        });
        assert_eq!(left, (30.0, 15));
        let (bs, _) = quotes(&d, &d.user(u.id).unwrap(), now).unwrap();
        assert_eq!(bs.data_ratio, 1.0);
    }

    #[test]
    fn upgrade_rows_name_their_account() {
        assert_eq!(target("upgrade:42"), Some(42));
        assert_eq!(target("upgrade:42:7"), Some(42));
        assert_eq!(target("upgrade:-1:7"), None);
        assert_eq!(target("vip"), None);
        assert!(fresh("upgrade:42:7") && !fresh("upgrade:42") && !fresh(""));
    }
}
