//! The one price list of the shop: every custom purchase is priced by the same formula (setting `pricing`,
//! defaults below). The mini app gets the same numbers (`custom_json`) and shows the same price; the price
//! the customer pays is always the one computed here.
//!
//! months(d) = max(d / 30, 0.65) up to a month, 1 + 0.85 × (d − 30) / 30 beyond it
//! time      = base × max(d / 30, 0.65) up to a month, base + (d / 30 − 1) × per month beyond it
//! price     = time + factor × volume + (users − 1) × per user × months(d)
//! custom    = price × (1 + margin), never under 115 % of a listed plan of the same service that it covers
//!             (as much volume, days and users or more; its price stretched by the formula to the custom
//!             plan's size), then up to the next rounding step (5,000)
//! volume    = the GB priced tier by tier (the first GB at one rate, the next at another, …)
//!
//! A custom purchase becomes a plan row with active = 2: never listed in the bot or the panel, payable once
//! like any plan, kept for the orders that point at it.

use crate::db::Db;
use serde_json::{json, Value};

/// The three services, in the order the shop shows them
#[cfg(test)]
pub const SERVICES: &[&str] = &["v2ray", "game", "vip"];

/// One service's part of the price
#[derive(Clone, Debug, PartialEq)]
pub struct Svc {
    pub base: f64,
    pub factor: f64,
    pub user: f64,
    pub month: f64,
}

/// A listed plan a custom one must stay above: (service, GB, days, users, toman)
#[derive(Clone, Debug, PartialEq)]
pub struct Floor {
    pub svc: String,
    pub gb: f64,
    pub days: i64,
    pub users: i64,
    pub toman: i64,
}

/// A month is never priced under this part of a whole one (a 15-day plan is not half a 30-day one)
pub const MIN_MONTH: f64 = 0.65;
/// Each month after the first, for the extra users: this part of a whole one
pub const LONG_MONTH: f64 = 0.85;
/// A custom plan costs at least this percent more than a listed plan it covers
pub const FLOOR_PCT: f64 = 15.0;

/// The month-equivalents of `days` (extra users are paid for this many months)
pub fn months(days: i64) -> f64 {
    let d = days.max(1) as f64;
    if d <= 30.0 { (d / 30.0).max(MIN_MONTH) } else { 1.0 + LONG_MONTH * (d - 30.0) / 30.0 }
}

/// Up to the next multiple of `step` (a float a hair over a step, as 3 × 0.1, stays on it)
fn ceil_to(p: f64, step: f64) -> i64 {
    let rd = if step > 0.0 { step } else { 1000.0 };
    (((p / rd) - 1e-9).ceil().max(1.0) * rd) as i64
}

/// The whole price list
#[derive(Clone, Debug, PartialEq)]
pub struct Pricing {
    /// (up to this many GB, toman per GB in this tier); 0 = no upper end (the last tier)
    pub tiers: Vec<(f64, f64)>,
    pub v2ray: Svc,
    pub game: Svc,
    pub vip: Svc,
    /// extra percent on a custom purchase
    pub margin: f64,
    pub round: f64,
    pub min_gb: i64,
    pub max_gb: i64,
    pub min_days: i64,
    pub max_days: i64,
    pub step_days: i64,
    pub max_users: i64,
    /// the listed plans on sale (from the database, never from the setting): the profit floor
    pub floors: Vec<Floor>,
}

impl Default for Pricing {
    fn default() -> Self {
        Pricing {
            // these reproduce the shop's one-month VIP prices: 20 GB 80,000, 50 GB 110,000, 100 GB 170,000
            tiers: vec![(20.0, 1500.0), (50.0, 1000.0), (100.0, 1200.0), (0.0, 800.0)],
            v2ray: Svc { base: 25000.0, factor: 0.9, user: 20000.0, month: 30000.0 },
            game: Svc { base: 37000.0, factor: 0.9, user: 20000.0, month: 30000.0 },
            vip: Svc { base: 50000.0, factor: 1.0, user: 25000.0, month: 35000.0 },
            margin: 20.0,
            round: 5000.0,
            min_gb: 10,
            max_gb: 300,
            min_days: 15,
            max_days: 180,
            step_days: 15,
            max_users: 4,
            floors: vec![],
        }
    }
}

impl Pricing {
    pub fn svc(&self, s: &str) -> &Svc {
        match s {
            "v2ray" => &self.v2ray,
            "game" => &self.game,
            _ => &self.vip,
        }
    }

    /// The volume part, tier by tier
    pub fn volume(&self, gb: f64) -> f64 {
        let (mut prev, mut v) = (0.0f64, 0.0f64);
        for (upto, rate) in self.tiers.iter() {
            let top = if *upto <= 0.0 { f64::INFINITY } else { *upto };
            let take = gb.min(top) - prev;
            if take > 0.0 {
                v += take * rate;
            }
            if gb <= top {
                break;
            }
            prev = top;
        }
        v
    }

    /// The price before the margin and rounding: time, volume and the extra users (paid for every month)
    pub fn raw(&self, svc: &str, gb: f64, days: i64, users: i64) -> f64 {
        let s = self.svc(svc);
        let d = days.max(1) as f64;
        let time = if d <= 30.0 { s.base * (d / 30.0).max(MIN_MONTH) } else { s.base + (d / 30.0 - 1.0) * s.month };
        time + s.factor * self.volume(gb.max(0.0)) + ((users.max(1) - 1) as f64) * s.user * months(days)
    }

    /// The floor from the listed plans of `svc` that this size covers (their volume, days and users or more):
    /// each listed price stretched by the formula from its size to this one (a 60-day or a 2-user plan is never
    /// priced as the 30-day, 1-user one it covers), the dearest of them; 0 for none
    pub fn floor(&self, svc: &str, gb: f64, days: i64, users: i64) -> f64 {
        self.floors.iter()
            .filter(|f| f.svc == svc && f.gb > 0.0 && f.days > 0 && f.toman > 0 && f.gb <= gb + 1e-9 && f.days <= days && f.users.max(1) <= users.max(1))
            .map(|f| {
                let at = self.raw(svc, f.gb, f.days, f.users);
                let stretch = if at > 0.0 { self.raw(svc, gb, days, users) / at } else { 1.0 };
                f.toman as f64 * stretch.max(1.0)
            })
            .fold(0.0, f64::max)
    }

    /// Toman price of `gb` GB for `days` days and `users` users of a service; `custom` adds the margin and the
    /// profit floor and rounds up to the step (else to the nearest step)
    pub fn price(&self, svc: &str, gb: f64, days: i64, users: i64, custom: bool) -> i64 {
        let mut p = self.raw(svc, gb, days, users);
        let rd = if self.round > 0.0 { self.round } else { 1000.0 };
        if !custom {
            return ((p / rd).round() * rd).max(rd) as i64;
        }
        p *= 1.0 + self.margin / 100.0;
        p = p.max(self.floor(svc, gb, days, users) * (1.0 + FLOOR_PCT / 100.0));
        ceil_to(p, rd)
    }

    pub fn to_json(&self) -> Value {
        let s = |x: &Svc| json!({ "base": x.base, "factor": x.factor, "user": x.user, "month": x.month });
        json!({
            "tiers": self.tiers.iter().map(|(a, b)| json!([a, b])).collect::<Vec<_>>(),
            "services": { "v2ray": s(&self.v2ray), "game": s(&self.game), "vip": s(&self.vip) },
            "margin": self.margin, "round": self.round,
            "min_month": MIN_MONTH, "long_month": LONG_MONTH, "floor_pct": FLOOR_PCT,
            "floors": self.floors.iter().map(|f| json!([f.svc, f.gb, f.days, f.users, f.toman])).collect::<Vec<_>>(),
            "gb": [self.min_gb, self.max_gb], "days": [self.min_days, self.max_days, self.step_days], "users": self.max_users,
        })
    }
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(x) => x.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|x: &f64| x.is_finite())
}

/// The price list from a JSON object (any part missing or wrong keeps its default); Err for a value out of range
pub fn parse(v: &Value) -> Result<Pricing, String> {
    let mut p = Pricing::default();
    if let Some(a) = v["tiers"].as_array() {
        let mut t = vec![];
        for x in a {
            let (Some(upto), Some(rate)) = (num(&x[0]), num(&x[1])) else { return Err("tiers".into()) };
            if !(0.0..=100000.0).contains(&upto) || !(0.0..=1_000_000.0).contains(&rate) {
                return Err("tiers".into());
            }
            t.push((upto, rate));
        }
        // rising upper ends, the open one (0) last
        let ends: Vec<f64> = t.iter().map(|x| x.0).collect();
        let open = ends.iter().position(|e| *e <= 0.0);
        if t.is_empty() || open.is_some_and(|i| i != ends.len() - 1) || ends.iter().filter(|e| **e > 0.0).collect::<Vec<_>>().windows(2).any(|w| w[0] >= w[1]) {
            return Err("tiers".into());
        }
        if open.is_none() {
            let last = t.last().map(|x| x.1).unwrap_or(0.0);
            t.push((0.0, last));
        }
        p.tiers = t;
    }
    for (k, s) in [("v2ray", &mut p.v2ray), ("game", &mut p.game), ("vip", &mut p.vip)] {
        let o = &v["services"][k];
        for (f, slot, max) in [("base", &mut s.base, 10_000_000.0), ("factor", &mut s.factor, 10.0), ("user", &mut s.user, 10_000_000.0), ("month", &mut s.month, 10_000_000.0)] {
            if let Some(x) = num(&o[f]) {
                if !(0.0..=max).contains(&x) {
                    return Err(format!("{}.{}", k, f));
                }
                *slot = x;
            }
        }
    }
    if let Some(x) = num(&v["margin"]) {
        if !(0.0..=100.0).contains(&x) { return Err("margin".into()); }
        p.margin = x;
    }
    if let Some(x) = num(&v["round"]) {
        if !(1.0..=1_000_000.0).contains(&x) { return Err("round".into()); }
        p.round = x;
    }
    let int = |x: &Value| num(x).map(|f| f.round() as i64);
    if let (Some(a), Some(b)) = (int(&v["gb"][0]), int(&v["gb"][1])) {
        if a < 1 || b < a || b > 5000 { return Err("gb".into()); }
        (p.min_gb, p.max_gb) = (a, b);
    }
    if let (Some(a), Some(b)) = (int(&v["days"][0]), int(&v["days"][1])) {
        let st = int(&v["days"][2]).unwrap_or(p.step_days);
        if a < 1 || b < a || b > 730 || st < 1 { return Err("days".into()); }
        (p.min_days, p.max_days, p.step_days) = (a, b, st);
    }
    if let Some(u) = int(&v["users"]) {
        if !(1..=10).contains(&u) { return Err("users".into()); }
        p.max_users = u;
    }
    Ok(p)
}

/// The listed plans on sale (active 1, priced in toman), the custom plans' floor
fn floors(db: &Db) -> Vec<Floor> {
    db.with(|c| {
        let Ok(mut st) = c.prepare("SELECT COALESCE(service,'vip'),COALESCE(gb,0),COALESCE(days,0),COALESCE(conns,1),COALESCE(toman,0) FROM plans WHERE active=1 AND toman>0") else { return vec![] };
        st.query_map([], |r| Ok(Floor { svc: crate::api::plan_service(&r.get::<_, String>(0)?), gb: r.get(1)?, days: r.get(2)?, users: r.get(3)?, toman: r.get(4)? }))
            .map(|it| it.filter_map(|x| x.ok()).collect())
            .unwrap_or_default()
    })
}

/// The shop's price list (setting `pricing`; a broken one falls back to the defaults) with the listed plans
/// as its floor; kept for a minute while nothing in the database changes
pub fn pricing(db: &Db) -> Pricing {
    db.memo("shop_pricing", crate::db::MEMO_TTL, || {
        let mut p = serde_json::from_str::<Value>(&db.get("pricing")).ok().and_then(|v| parse(&v).ok()).unwrap_or_default();
        p.floors = floors(db);
        p
    })
}

/// 3.74: a price list still at the old margin (10 / 15 %) and the old 1,000 step moves to 20 % and 5,000, once
/// (meta flag `pricing_v374`); every other value the admin set stays. True when it changed the setting.
pub fn pricing_once(db: &Db) -> bool {
    if db.get("pricing_v374") == "1" {
        return false;
    }
    let raw = db.get("pricing");
    let mut changed = false;
    if let Some(mut v) = serde_json::from_str::<Value>(&raw).ok().filter(|v| v.is_object()) {
        let m = num(&v["margin"]);
        let r = num(&v["round"]);
        let old_m = m.is_none() || m == Some(10.0) || m == Some(15.0);
        let old_r = r.is_none() || r == Some(1000.0);
        if old_m && old_r {
            v["margin"] = json!(20.0);
            v["round"] = json!(5000.0);
            if let Ok(p) = parse(&v) {
                db.set("pricing", &p.to_json().to_string());
                changed = true;
            }
        }
    }
    db.set("pricing_v374", "1");
    changed
}

/// Whether customers may build their own plan
pub fn custom_on(db: &Db) -> bool {
    db.get("cp_on") != "0"
}

/// A service's name in a plan's name
pub fn service_name(s: &str) -> &'static str {
    match s {
        "v2ray" => "V2Ray",
        "game" => "WireGuard / Amnezia",
        _ => "VIP",
    }
}

/// The plan row of one custom purchase (an identical earlier one is reused); Err says what is not allowed
pub fn custom_plan(db: &Db, _requested: &str, gb: i64, days: i64, users: i64) -> Result<i64, String> {
    let p = pricing(db);
    if !custom_on(db) {
        return Err("custom purchase is off".into());
    }
    // 3.77: every plan is the whole service; an old mini app or button that names another one still gets `vip`
    let svc = "vip".to_string();
    if gb < p.min_gb || gb > p.max_gb || days < p.min_days || days > p.max_days || (days - p.min_days) % p.step_days != 0 || users < 1 || users > p.max_users {
        return Err("that volume, duration or number of users is not offered".into());
    }
    let toman = p.price(&svc, gb as f64, days, users, true);
    let name = format!("دلخواه {} · {} گیگ · {} روزه{}", service_name(&svc), gb, days, if users > 1 { format!(" · {} کاربره", users) } else { String::new() });
    let old: Option<i64> = db.with(|c| {
        c.query_row("SELECT id FROM plans WHERE active=2 AND name=?1 AND toman=?2 AND gb=?3 AND days=?4 AND conns=?5 AND service=?6",
            rusqlite::params![name, toman, gb as f64, days, users, svc], |r| r.get(0)).ok()
    });
    if let Some(id) = old {
        return Ok(id);
    }
    db.with(|c| {
        c.execute("INSERT INTO plans(name,days,gb,toman,usd,conns,countries,active,category,service) VALUES(?1,?2,?3,?4,0,?5,0,2,'',?6)",
            rusqlite::params![name, days, gb as f64, toman, users, svc]).map_err(|e| e.to_string())?;
        Ok(c.last_insert_rowid())
    })
}

/// The price of upgrading account `u` in place to vip: what vip costs for what is left of it (its remaining
/// volume and days, its users) minus what its own service costs for the same, never below one rounding step.
/// An account without an end date is priced for 30 days, one without a volume limit for the largest volume sold.
pub fn upgrade_price(p: &Pricing, u: &crate::db::User) -> i64 {
    let now = crate::util::now();
    let days = if u.expires_at > 0 { ((u.expires_at - now).max(0) + 86399) / 86400 } else { 30 };
    let gb = if u.limit_gb > 0.0 { (u.limit_gb - u.used_gb()).max(0.0) } else { p.max_gb as f64 };
    let users = u.max_conn.max(1);
    let have = u.tier().service();
    let rd = if p.round > 0.0 { p.round } else { 1000.0 };
    let diff = p.price("vip", gb, days.max(1), users, false) - p.price(have, gb, days.max(1), users, false);
    ((diff as f64 / rd).round() * rd).max(rd) as i64
}

/// The plan an in-place upgrade of account `u` to vip is paid with: hidden (active 2), its category names the
/// account (`upgrade:<id>`), no days and no volume (the upgrade never changes them). A fresh row each time, so the
/// price is today's. Err when the account cannot be upgraded.
pub fn upgrade_plan(db: &Db, u: &crate::db::User) -> Result<(i64, i64), String> {
    if !u.tier().upgrades_to(crate::access::Tier::Vip) {
        return Err("this account is already vip".into());
    }
    if !u.active() {
        return Err("only an active account can be upgraded; renew it first".into());
    }
    let toman = upgrade_price(&pricing(db), u);
    let name = format!("ارتقا به VIP · {}", u.username);
    db.with(|c| {
        c.execute("INSERT INTO plans(name,days,gb,toman,usd,conns,countries,active,category,service) VALUES(?1,0,0,?2,0,?3,0,2,?4,'vip')",
            rusqlite::params![name, toman, u.max_conn.max(1), format!("upgrade:{}", u.id)]).map_err(|e| e.to_string())?;
        Ok((c.last_insert_rowid(), toman))
    })
}

/// The account an upgrade plan is for (None for every other plan)
pub fn upgrade_target(category: &str) -> Option<i64> {
    category.strip_prefix("upgrade:").and_then(|x| x.parse().ok()).filter(|x: &i64| *x > 0)
}

/// The badges of the two featured plans of each service (the mini app gives them a glow)
pub const BADGE_OFFER: &str = "🔥 پرفروش";
pub const BADGE_BEST: &str = "⭐ ویژه";

/// The curated catalog (3.77): four all-in-one plans at fixed prices, every one the whole service (`vip`: the Kanki
/// app's activation code, the one subscription link and the Amnezia / WireGuard files on one volume):
/// (service, gb, users, toman, badge). Every plan is 30 days.
pub const CURATED: [(&str, f64, i64, i64, &str); 4] = [
    ("vip", 20.0, 1, 125_000, ""),
    ("vip", 50.0, 1, 185_000, BADGE_OFFER),
    ("vip", 50.0, 2, 230_000, ""),
    ("vip", 100.0, 2, 320_000, BADGE_BEST),
];

/// The days of every curated plan
pub const CURATED_DAYS: i64 = 30;

/// The listed plans of every service: (service, name, days, gb, users, toman, badge, category)
pub fn standard_plans(_p: &Pricing) -> Vec<(&'static str, String, i64, f64, i64, i64, &'static str, &'static str)> {
    CURATED.iter().map(|(svc, gb, users, toman, badge)| {
        let name = format!("{} · {} گیگ · {} روزه · {} کاربر", service_name(svc), gb, CURATED_DAYS, users);
        (*svc, name, CURATED_DAYS, *gb, *users, *toman, *badge, "")
    }).collect()
}

/// Puts the curated plans on sale in place of every plan on sale now, in one transaction (all or nothing).
/// A listed or retired plan (active 0 / 1) no order points at is deleted; one an order points at is only retired
/// (active 0), so every order keeps its plan's name and service. Custom purchases and upgrades (active 2) stay.
/// Returns how many plans were added (0 when the transaction failed and nothing changed).
pub fn load_standard(db: &Db) -> usize {
    let p = pricing(db);
    let list = standard_plans(&p);
    let res = db.immediate(|c| {
        let e = |x: rusqlite::Error| x.to_string();
        c.execute("DELETE FROM plans WHERE COALESCE(active,1) IN (0,1) AND id NOT IN (SELECT DISTINCT plan_id FROM orders WHERE plan_id IS NOT NULL)", []).map_err(e)?;
        c.execute("UPDATE plans SET active=0 WHERE active=1", []).map_err(e)?;
        let mut n = 0;
        for (svc, name, days, gb, users, t, badge, cat) in &list {
            c.execute("INSERT INTO plans(name,days,gb,toman,usd,conns,countries,active,category,style,service,badge,old_toman) VALUES(?1,?2,?3,?4,0,?5,0,1,?6,'',?7,?8,0)",
                rusqlite::params![name, days, gb, t, users, cat, svc, badge]).map_err(e)?;
            n += 1;
        }
        Ok(n)
    });
    match res {
        Ok(n) => n,
        Err(e) => {
            eprintln!("plans: the curated catalog was not loaded: {}", e);
            0
        }
    }
}

/// The curated catalog replaces the old plans once (meta flag `CURATED_FLAG`, set only when the load
/// succeeded); after that the admin's own changes are never overwritten. True when it ran now.
pub fn curated_once(db: &Db) -> bool {
    // 3.77: the one all-in-one catalog replaces the three-service one once more (`plans_curated_v2`)
    if db.get(CURATED_FLAG) == "1" {
        return false;
    }
    if load_standard(db) == CURATED.len() {
        db.set(CURATED_FLAG, "1");
        return true;
    }
    false
}

/// The meta flag of the catalog load that ran
pub const CURATED_FLAG: &str = "plans_curated_v2";

/// For the mini app: the price list and the custom purchase switch, so the page shows the price while the
/// buyer chooses
pub fn custom_json(db: &Db) -> Value {
    let mut v = pricing(db).to_json();
    v["on"] = json!(custom_on(db));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default price list with the curated catalog as its floor (as `pricing(db)` gives after the migration)
    fn with_curated() -> Pricing {
        Pricing {
            floors: CURATED.iter().map(|(svc, gb, users, toman, _)| Floor { svc: svc.to_string(), gb: *gb, days: CURATED_DAYS, users: *users, toman: *toman }).collect(),
            ..Default::default()
        }
    }

    const DAYS: [i64; 8] = [15, 30, 45, 60, 75, 90, 120, 180];

    #[test]
    fn the_formula_scales_users_with_time_and_never_prices_a_short_plan_as_a_fraction() {
        let p = Pricing::default();
        assert_eq!((months(15), months(20), months(30)), (0.65, 20.0 / 30.0, 1.0));
        assert!((months(60) - 1.85).abs() < 1e-9 && (months(180) - (1.0 + 0.85 * 5.0)).abs() < 1e-9);
        // 15 days: the time part is 65 % of a month, never a negative month
        let v = &p.v2ray;
        assert!((p.raw("v2ray", 20.0, 15, 1) - (v.base * 0.65 + v.factor * p.volume(20.0))).abs() < 1e-6);
        // an extra user costs a month's fee for every month of the plan (the later ones at 85 %)
        for d in DAYS {
            for u in 1..4 {
                let extra = p.raw("vip", 50.0, d, u + 1) - p.raw("vip", 50.0, d, u);
                assert!((extra - p.vip.user * months(d)).abs() < 1e-6, "{} days {} users", d, u);
            }
        }
        // 180 days for 4 users: the users alone are more than 5 months of three extra users at the base fee
        let users_part = p.raw("game", 100.0, 180, 4) - p.raw("game", 100.0, 180, 1);
        assert!(users_part >= 3.0 * p.game.user * 5.0, "{}", users_part);
        // the same numbers the mini app shows (its copy of the formula is checked against these in the audit)
        for (s, gb, d, u, t) in [("v2ray", 10.0, 15, 1, 40000), ("vip", 120.0, 90, 3, 470000), ("game", 75.0, 45, 2, 195000), ("v2ray", 255.0, 105, 4, 610000), ("game", 300.0, 180, 4, 905000)] {
            assert_eq!(p.price(s, gb, d, u, true), t, "{} {} GB {} days {} users", s, gb, d, u);
        }
    }

    #[test]
    fn custom_prices_rise_with_every_choice_end_on_5000_and_stay_above_the_listed_plans() {
        let p = with_curated();
        let bare = Pricing::default();
        let gbs: Vec<i64> = (2..=60).map(|x| x * 5).collect();
        for svc in SERVICES {
            for d in DAYS {
                for u in 1..=4 {
                    let mut last = 0;
                    for g in &gbs {
                        let gb = *g as f64;
                        let t = p.price(svc, gb, d, u, true);
                        assert_eq!(t % 5000, 0, "{} {} {} {}: {}", svc, gb, d, u, t);
                        // never cheaper for more volume
                        assert!(t >= last, "{} {} GB {} d {} u: {} < {}", svc, gb, d, u, t, last);
                        last = t;
                        // never cheaper for more days or more users
                        if let Some(nd) = DAYS.iter().find(|x| **x > d) {
                            assert!(p.price(svc, gb, *nd, u, true) > t, "{} {} GB {}→{} d {} u", svc, gb, d, nd, u);
                        }
                        if u < 4 {
                            assert!(p.price(svc, gb, d, u + 1, true) > t, "{} {} GB {} d {}→{} u", svc, gb, d, u, u + 1);
                        }
                        // the formula alone (no floor) rises with every 10 GB
                        if gb + 10.0 <= 300.0 {
                            assert!(bare.price(svc, gb + 10.0, d, u, true) > bare.price(svc, gb, d, u, true), "{} {} GB", svc, gb);
                        }
                        // at least 15 % over every listed plan of the service that it covers
                        for f in p.floors.iter().filter(|f| f.svc == *svc && f.gb <= gb && f.days <= d && f.users <= u) {
                            assert!(t as f64 >= f.toman as f64 * 1.15, "{} {} GB {} d {} u: {} vs listed {}", svc, gb, d, u, t, f.toman);
                        }
                        // a 15-day plan is its own price: under the 30-day one, over 65 % of the time part
                        if d == 15 {
                            assert!(t < p.price(svc, gb, 30, u, true), "{} {} GB {} u", svc, gb, u);
                        }
                    }
                }
            }
        }
        // the exact size of a listed plan costs 15 % more, rounded up: 50 GB · 30 days · 1 user of VIP (185,000)
        assert_eq!(p.price("vip", 50.0, 30, 1, true), 215000);
        assert_eq!(p.price("vip", 20.0, 30, 1, true), 145000);
        assert_eq!(p.price("vip", 100.0, 30, 2, true), 385000);
        // a listed plan of another service is never a floor (3.77: every listed plan is the whole service)
        assert!(p.price("v2ray", 100.0, 30, 2, true) < p.price("vip", 100.0, 30, 2, true));
        // a floor without a matching size (more users than any listed plan) still applies to the bigger plan
        assert!(p.price("vip", 100.0, 60, 3, true) as f64 >= 320000.0 * 1.15);
    }

    #[test]
    fn the_old_margin_and_step_move_once_and_an_admins_own_values_stay() {
        let d = db();
        // the old defaults (10 %, 1,000) with the admin's own VIP base
        d.set("pricing", &json!({"margin": 10, "round": 1000, "services": {"vip": {"base": 61000}}}).to_string());
        assert!(pricing_once(&d));
        let p = pricing(&d);
        assert_eq!((p.margin, p.round, p.vip.base), (20.0, 5000.0, 61000.0));
        assert!(!pricing_once(&d));
        // an admin who set their own margin keeps it
        let d = db();
        d.set("pricing", &json!({"margin": 25, "round": 1000}).to_string());
        assert!(!pricing_once(&d));
        assert_eq!((pricing(&d).margin, pricing(&d).round), (25.0, 1000.0));
        // nothing saved: the new defaults already apply
        let d = db();
        assert!(!pricing_once(&d));
        assert_eq!((pricing(&d).margin, pricing(&d).round), (20.0, 5000.0));
    }

    #[test]
    fn the_kept_price_list_follows_every_change_at_once() {
        let d = db();
        assert!(curated_once(&d));
        let before = pricing(&d);
        assert_eq!(before.floors.len(), 4);
        // the admin raises a listed plan: the floor (and the custom price) follows on the very next read
        d.exec("UPDATE plans SET toman=400000 WHERE active=1 AND service='vip' AND gb=50 AND conns=1", &[]).unwrap();
        assert_eq!(pricing(&d).price("vip", 50.0, 30, 1, true), 460000);
        d.set("pricing", &json!({"margin": 30}).to_string());
        assert_eq!(pricing(&d).margin, 30.0);
        // a retired plan is no floor
        d.exec("UPDATE plans SET active=0 WHERE service='vip' AND gb=50 AND conns=1", &[]).unwrap();
        assert!(pricing(&d).price("vip", 50.0, 30, 1, true) < 460000);
    }

    #[test]
    fn a_price_list_is_read_with_its_defaults_and_checked() {
        let p = parse(&json!({ "services": { "vip": { "base": "60000" } }, "margin": 5 })).unwrap();
        assert!(Pricing::default().to_json()["floors"].as_array().is_some_and(|a| a.is_empty()));
        assert_eq!((p.vip.base, p.vip.user, p.margin), (60000.0, 25000.0, 5.0));
        assert!(parse(&json!({ "margin": 500 })).is_err());
        assert!(parse(&json!({ "tiers": [[50, 1000], [20, 900]] })).is_err());
        assert!(parse(&json!({ "tiers": [[0, 1000], [20, 900]] })).is_err());
        // a list without an open end keeps its last rate for the rest
        let p = parse(&json!({ "tiers": [[20, 1000]] })).unwrap();
        assert_eq!(p.tiers, vec![(20.0, 1000.0), (0.0, 1000.0)]);
        assert_eq!(parse(&p.to_json()).unwrap(), p);
        assert_eq!(parse(&Pricing::default().to_json()).unwrap(), Pricing::default());
    }

    fn db() -> Db {
        let dir = std::env::temp_dir().join(format!("kanki-shop-test-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        Db::open(dir.join("kanki.db").to_str().unwrap())
    }

    #[test]
    fn a_custom_plan_is_priced_hidden_and_made_once() {
        let d = db();
        let a = custom_plan(&d, "vip", 25, 30, 1).unwrap();
        assert_eq!(custom_plan(&d, "vip", 25, 30, 1).unwrap(), a);
        // 3.77: every plan is the whole service; an old button that names another service gets the same plan
        assert_eq!(custom_plan(&d, "game", 25, 30, 1).unwrap(), a);
        assert_eq!(custom_plan(&d, "v2ray", 25, 30, 1).unwrap(), a);
        let (toman, active, svc): (i64, i64, String) = d.with(|c| c.query_row("SELECT toman,active,service FROM plans WHERE id=?1", [a], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap());
        assert_eq!((toman, active, svc.as_str()), (pricing(&d).price("vip", 25.0, 30, 1, true), 2, "vip"));
        // outside what is offered
        assert!(custom_plan(&d, "vip", 5, 30, 1).is_err());
        assert!(custom_plan(&d, "vip", 25, 40, 1).is_err());
        assert!(custom_plan(&d, "vip", 25, 30, 5).is_err());
        assert!(custom_plan(&d, "vip", 301, 30, 1).is_err());
        d.set("cp_on", "0");
        assert!(custom_plan(&d, "vip", 25, 30, 1).is_err());
    }

    #[test]
    fn the_curated_plans_replace_the_old_ones_once_and_keep_history() {
        let d = db();
        d.exec("INSERT INTO plans(name,days,gb,toman,active) VALUES('old',30,10,1000,1)", &[]).unwrap();
        d.exec("INSERT INTO plans(name,days,gb,toman,active) VALUES('sold',30,10,2000,1)", &[]).unwrap();
        d.exec("INSERT INTO plans(name,days,gb,toman,active) VALUES('retired',30,10,3000,0)", &[]).unwrap();
        let sold: i64 = d.with(|c| c.query_row("SELECT id FROM plans WHERE name='sold'", [], |r| r.get(0)).unwrap());
        d.exec("INSERT INTO orders(tg_id,plan_id,kind,status,created) VALUES(1,?1,'new','done',0)", &[&sold]).unwrap();
        let custom = custom_plan(&d, "vip", 25, 30, 1).unwrap();
        assert!(curated_once(&d));
        let on: Vec<(String, f64, i64, i64, String)> = d.with(|c| {
            let mut s = c.prepare("SELECT service,gb,conns,toman,badge FROM plans WHERE active=1 ORDER BY id").unwrap();
            let v = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap().filter_map(|x| x.ok()).collect();
            v
        });
        assert_eq!(on.len(), 4);
        assert!(on.iter().all(|x| x.0 == "vip"), "{:?}", on);
        assert!(on.contains(&("vip".into(), 20.0, 1, 125000, String::new())));
        assert!(on.contains(&("vip".into(), 50.0, 1, 185000, BADGE_OFFER.into())));
        assert!(on.contains(&("vip".into(), 100.0, 2, 320000, BADGE_BEST.into())));
        // the plan an order points at is retired, not deleted; the others are gone; the custom purchase stays
        let left = |n: &str| d.with(|c| c.query_row("SELECT COUNT(*) FROM plans WHERE name=?1", [n], |r| r.get::<_, i64>(0)).unwrap());
        assert_eq!((left("old"), left("retired"), left("sold")), (0, 0, 1));
        let st: i64 = d.with(|c| c.query_row("SELECT active FROM plans WHERE id=?1", [sold], |r| r.get(0)).unwrap());
        assert_eq!(st, 0);
        let cs: i64 = d.with(|c| c.query_row("SELECT active FROM plans WHERE id=?1", [custom], |r| r.get(0)).unwrap());
        assert_eq!(cs, 2);
        let name: String = d.with(|c| c.query_row("SELECT COALESCE(p.name,'') FROM orders o LEFT JOIN plans p ON p.id=o.plan_id", [], |r| r.get(0)).unwrap());
        assert_eq!(name, "sold");
        // the admin's change after the migration is never overwritten
        d.exec("UPDATE plans SET toman=77000 WHERE active=1 AND service='vip' AND gb=20", &[]).unwrap();
        assert!(!curated_once(&d));
        let t: i64 = d.with(|c| c.query_row("SELECT toman FROM plans WHERE active=1 AND service='vip' AND gb=20", [], |r| r.get(0)).unwrap());
        assert_eq!(t, 77000);
    }

    #[test]
    fn a_failed_catalog_load_changes_nothing_and_stays_pending() {
        let d = db();
        d.exec("INSERT INTO plans(name,days,gb,toman,active) VALUES('old',30,10,1000,1)", &[]).unwrap();
        // a trigger that refuses new plans makes the load fail half-way: everything rolls back
        d.with(|c| c.execute_batch("CREATE TRIGGER no_new BEFORE INSERT ON plans WHEN NEW.toman=125000 BEGIN SELECT RAISE(ABORT,'refused'); END;")).unwrap();
        assert!(!curated_once(&d));
        let (n, old): (i64, i64) = d.with(|c| c.query_row("SELECT COUNT(*), SUM(name='old' AND active=1) FROM plans", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap());
        assert_eq!((n, old), (1, 1));
        assert_ne!(d.get(CURATED_FLAG), "1");
        d.with(|c| c.execute_batch("DROP TRIGGER no_new;")).unwrap();
        assert!(curated_once(&d));
    }
}
