//! The one price list of the shop: every custom purchase is priced by the same formula (setting `pricing`,
//! defaults below). The mini app gets the same numbers (`custom_json`) and shows the same price; the price
//! the customer pays is always the one computed here.
//!
//! months(d) = max(d / 30, 0.65) up to a month, 1 + 0.85 × (d − 30) / 30 beyond it
//! time      = base × max(d / 30, 0.65) up to a month, base + (d / 30 − 1) × per month beyond it
//! price     = time + factor × volume + (users − 1) × per user × months(d)
//! custom    = price × (1 + margin), never under (1 + floor) × a listed plan of the same service that it covers
//!             (as much volume, days and users or more; its price stretched by the formula to the custom
//!             plan's size; with `even` every listed plan of the service, the bigger ones too), then up to the next rounding step (5,000), and never over the cheapest listed plan of
//!             the service that gives at least as much: the size of a listed plan costs the listed price here too
//! volume    = the GB priced tier by tier (the first GB at one rate, the next at another, …)
//!
//! A custom purchase becomes a plan row with active = 2: never listed in the bot or the panel, payable once
//! like any plan, kept for the orders that point at it.

use crate::db::Db;
use rusqlite::OptionalExtension;
use serde_json::{json, Value};

/// The three tiers, in the order the shop's tests walk them
#[cfg(test)]
pub const SERVICES: &[&str] = &["basic", "pro", "vip"];

/// One service's part of the price
#[derive(Clone, Debug, PartialEq)]
pub struct Svc {
    pub base: f64,
    pub factor: f64,
    pub user: f64,
    pub month: f64,
    /// 3.78: the admin's multiplier of this tier's custom plans (1 = the formula as it is)
    pub mult: f64,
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
/// A custom plan costs at least this percent more than a listed plan it covers (the default of `Pricing::floor_pct`)
pub const FLOOR_PCT: f64 = 15.0;

/// The month-equivalents of `days` (extra users are paid for this many months)
pub fn months(days: i64) -> f64 {
    let d = days.max(1) as f64;
    if d <= 30.0 {
        (d / 30.0).max(MIN_MONTH)
    } else {
        1.0 + LONG_MONTH * (d - 30.0) / 30.0
    }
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
    pub basic: Svc,
    pub pro: Svc,
    pub vip: Svc,
    /// extra percent on a custom purchase
    pub margin: f64,
    /// percent a custom plan stays above the listed plans it is held against
    pub floor_pct: f64,
    /// held against every listed plan, not only the ones it covers: a little less than a listed plan is no way around it
    pub even: bool,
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
            tiers: vec![
                (20.0, 1500.0),
                (50.0, 1000.0),
                (100.0, 1200.0),
                (0.0, 800.0),
            ],
            basic: Svc {
                base: 25000.0,
                factor: 0.9,
                user: 20000.0,
                month: 30000.0,
                mult: 1.0,
            },
            pro: Svc {
                base: 37000.0,
                factor: 0.9,
                user: 20000.0,
                month: 30000.0,
                mult: 1.0,
            },
            vip: Svc {
                base: 50000.0,
                factor: 1.0,
                user: 25000.0,
                month: 35000.0,
                mult: 1.0,
            },
            margin: 20.0,
            floor_pct: FLOOR_PCT,
            even: false,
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
    /// The part of a tier ('basic' / 'pro' / 'vip'; the names before 3.78 read as their tier)
    pub fn svc(&self, s: &str) -> &Svc {
        match crate::access::Tier::of_service(s) {
            crate::access::Tier::Basic => &self.basic,
            crate::access::Tier::Pro => &self.pro,
            crate::access::Tier::Vip => &self.vip,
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
        let time = if d <= 30.0 {
            s.base * (d / 30.0).max(MIN_MONTH)
        } else {
            s.base + (d / 30.0 - 1.0) * s.month
        };
        time + s.factor * self.volume(gb.max(0.0))
            + ((users.max(1) - 1) as f64) * s.user * months(days)
    }

    /// The listed plans of `svc` that have a volume, a length and a price
    fn listed(&self, svc: &str) -> impl Iterator<Item = &Floor> {
        let svc = crate::api::plan_service(svc);
        self.floors
            .iter()
            .filter(move |f| f.svc == svc && f.gb > 0.0 && f.days > 0 && f.toman > 0)
    }

    /// The cheapest listed plan of `svc` that gives at least this size, if there is one: a custom plan never costs
    /// more than it (nobody pays more for the same, or for less)
    pub fn cap(&self, svc: &str, gb: f64, days: i64, users: i64) -> Option<i64> {
        self.listed(svc)
            .filter(|f| f.gb + 1e-9 >= gb && f.days >= days && f.users.max(1) >= users.max(1))
            .map(|f| f.toman)
            .min()
    }

    /// The floor from the listed plans of `svc` that this size covers (their volume, days and users or more):
    /// each listed price stretched by the formula from its size to this one (a 60-day or a 2-user plan is never
    /// priced as the 30-day, 1-user one it covers), the dearest of them; 0 for none. `even`: every listed plan of
    /// `svc`, a bigger one shrunk to this size the same way
    pub fn floor(&self, svc: &str, gb: f64, days: i64, users: i64) -> f64 {
        self.listed(svc)
            .filter(|f| {
                self.even || (f.gb <= gb + 1e-9 && f.days <= days && f.users.max(1) <= users.max(1))
            })
            .map(|f| {
                let at = self.raw(svc, f.gb, f.days, f.users);
                let stretch = if at > 0.0 {
                    self.raw(svc, gb, days, users) / at
                } else {
                    1.0
                };
                f.toman as f64 * stretch.max(if self.even { 0.0 } else { 1.0 })
            })
            .fold(0.0, f64::max)
    }

    /// Toman price of `gb` GB for `days` days and `users` users of a service; `custom` adds the margin and the
    /// profit floor and rounds up to the step (else to the nearest step), and stops at the listed plan that gives as much
    pub fn price(&self, svc: &str, gb: f64, days: i64, users: i64, custom: bool) -> i64 {
        let mut p = self.raw(svc, gb, days, users);
        let rd = if self.round > 0.0 { self.round } else { 1000.0 };
        if !custom {
            return ((p / rd).round() * rd).max(rd) as i64;
        }
        p *= (1.0 + self.margin / 100.0) * self.svc(svc).mult;
        p = p.max(self.floor(svc, gb, days, users) * (1.0 + self.floor_pct / 100.0));
        let toman = ceil_to(p, rd);
        self.cap(svc, gb, days, users)
            .map_or(toman, |listed| toman.min(listed))
    }

    /// What this list comes to, for the owner: the days nearest to a month, and the price of some volumes for one user
    pub fn samples(&self, svc: &str) -> (i64, Vec<(i64, i64)>) {
        let step = self.step_days.max(1);
        let most = (self.max_days - self.min_days) / step;
        let days = self.min_days + ((30 - self.min_days).max(0) / step).min(most) * step;
        let mut gbs = vec![self.min_gb, 20, 30, 45, 50, 100, 200, self.max_gb];
        gbs.retain(|g| (self.min_gb..=self.max_gb).contains(g));
        gbs.sort_unstable();
        gbs.dedup();
        let price = |gb: i64| (gb, self.price(svc, gb as f64, days, 1, true));
        (days, gbs.into_iter().map(price).collect())
    }

    pub fn to_json(&self) -> Value {
        let s = |x: &Svc| json!({ "base": x.base, "factor": x.factor, "user": x.user, "month": x.month, "mult": x.mult });
        json!({
            "tiers": self.tiers.iter().map(|(a, b)| json!([a, b])).collect::<Vec<_>>(),
            "services": { "basic": s(&self.basic), "pro": s(&self.pro), "vip": s(&self.vip) },
            "margin": self.margin, "round": self.round, "floor_pct": self.floor_pct, "even": self.even,
            "min_month": MIN_MONTH, "long_month": LONG_MONTH,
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
/// 3.85: a part that is there but is not what it should be (a word for a number, a list that is not one) is an Err too,
/// and at most `MAX_TIERS` volume tiers.
pub fn parse(v: &Value) -> Result<Pricing, String> {
    let mut p = Pricing::default();
    if !v.is_object() {
        return Err("pricing".into());
    }
    // a value given must be a number (a missing or null one keeps its default)
    let given = |x: &Value, what: &str| -> Result<Option<f64>, String> {
        match x {
            Value::Null => Ok(None),
            x => num(x).map(Some).ok_or_else(|| what.to_string()),
        }
    };
    match &v["tiers"] {
        Value::Null => {}
        Value::Array(a) if !a.is_empty() && a.len() <= MAX_TIERS => {}
        _ => return Err("tiers".into()),
    }
    for k in ["gb", "days"] {
        if !matches!(&v[k], Value::Null | Value::Array(_)) {
            return Err(k.into());
        }
    }
    if let Some(a) = v["tiers"].as_array() {
        let mut t = vec![];
        for x in a {
            let (Some(upto), Some(rate)) = (num(&x[0]), num(&x[1])) else {
                return Err("tiers".into());
            };
            if !(0.0..=100000.0).contains(&upto) || !(0.0..=1_000_000.0).contains(&rate) {
                return Err("tiers".into());
            }
            t.push((upto, rate));
        }
        // rising upper ends, the open one (0) last
        let ends: Vec<f64> = t.iter().map(|x| x.0).collect();
        let open = ends.iter().position(|e| *e <= 0.0);
        if t.is_empty()
            || open.is_some_and(|i| i != ends.len() - 1)
            || ends
                .iter()
                .filter(|e| **e > 0.0)
                .collect::<Vec<_>>()
                .windows(2)
                .any(|w| w[0] >= w[1])
        {
            return Err("tiers".into());
        }
        if open.is_none() {
            let last = t.last().map(|x| x.1).unwrap_or(0.0);
            t.push((0.0, last));
        }
        p.tiers = t;
    }
    // 3.78: the tiers' keys; a price list saved before keeps its parts under the old names ('v2ray', 'game')
    for (k, old, s) in [
        ("basic", "v2ray", &mut p.basic),
        ("pro", "game", &mut p.pro),
        ("vip", "vip", &mut p.vip),
    ] {
        let (o, was) = (&v["services"][k], &v["services"][old]);
        for (f, slot, max) in [
            ("base", &mut s.base, 10_000_000.0),
            ("factor", &mut s.factor, 10.0),
            ("user", &mut s.user, 10_000_000.0),
            ("month", &mut s.month, 10_000_000.0),
            ("mult", &mut s.mult, 5.0),
        ] {
            // each value under the tier's name, else under its name before 3.78
            let x = match given(&o[f], &format!("{}.{}", k, f))? {
                Some(x) => Some(x),
                None => given(&was[f], &format!("{}.{}", k, f))?,
            };
            if let Some(x) = x {
                if !(0.0..=max).contains(&x) || (f == "mult" && x < 0.5) {
                    return Err(format!("{}.{}", k, f));
                }
                *slot = x;
            }
        }
    }
    if let Some(x) = given(&v["margin"], "margin")? {
        if !(0.0..=100.0).contains(&x) {
            return Err("margin".into());
        }
        p.margin = x;
    }
    if let Some(x) = given(&v["floor_pct"], "floor_pct")? {
        if !(0.0..=100.0).contains(&x) {
            return Err("floor_pct".into());
        }
        p.floor_pct = x;
    }
    match &v["even"] {
        Value::Null => {}
        Value::Bool(x) => p.even = *x,
        _ => return Err("even".into()),
    }
    if let Some(x) = given(&v["round"], "round")? {
        if !(1.0..=1_000_000.0).contains(&x) {
            return Err("round".into());
        }
        p.round = x;
    }
    let int = |x: &Value, what: &str| given(x, what).map(|o| o.map(|f| f.round() as i64));
    if let (Some(a), Some(b)) = (int(&v["gb"][0], "gb")?, int(&v["gb"][1], "gb")?) {
        if a < 1 || b < a || b > 5000 {
            return Err("gb".into());
        }
        (p.min_gb, p.max_gb) = (a, b);
    }
    if let (Some(a), Some(b)) = (int(&v["days"][0], "days")?, int(&v["days"][1], "days")?) {
        let st = int(&v["days"][2], "days")?.unwrap_or(p.step_days);
        if a < 1 || b < a || b > 730 || st < 1 {
            return Err("days".into());
        }
        (p.min_days, p.max_days, p.step_days) = (a, b, st);
    }
    if let Some(u) = int(&v["users"], "users")? {
        if !(1..=10).contains(&u) {
            return Err("users".into());
        }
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
        let mut p = serde_json::from_str::<Value>(&db.get("pricing"))
            .ok()
            .and_then(|v| parse(&v).ok())
            .unwrap_or_default();
        p.floors = floors(db);
        p
    })
}

/// Whether customers may build their own plan
pub fn custom_on(db: &Db) -> bool {
    db.get("cp_on") != "0"
}

/// A tier's name in a plan's name
pub fn service_name(s: &str) -> &'static str {
    crate::access::Tier::of_service(s).label()
}

/// A custom purchase of tier `requested` priced, nothing written: (name, service, toman); Err says what is not allowed
pub fn custom_quote(
    db: &Db,
    requested: &str,
    gb: i64,
    days: i64,
    users: i64,
) -> Result<(String, String, i64), String> {
    let p = pricing(db);
    if !custom_on(db) {
        return Err("custom purchase is off".into());
    }
    let svc = crate::access::Tier::of_service(requested)
        .as_str()
        .to_string();
    if gb < p.min_gb
        || gb > p.max_gb
        || days < p.min_days
        || days > p.max_days
        || p.step_days <= 0
        || (days - p.min_days) % p.step_days != 0
        || users < 1
        || users > p.max_users
    {
        return Err("that volume, duration or number of users is not offered".into());
    }
    let toman = p.price(&svc, gb as f64, days, users, true);
    let name = format!(
        "دلخواه {} گیگ · {} روزه{}",
        gb,
        days,
        if users > 1 {
            format!(" · {} کاربره", users)
        } else {
            String::new()
        }
    );
    Ok((name, svc, toman))
}

/// The plan row of a custom purchase (active 2): the same one again for the same size and price, made in one
/// transaction (two purchases at once never make two rows)
pub fn custom_plan(
    db: &Db,
    requested: &str,
    gb: i64,
    days: i64,
    users: i64,
) -> Result<i64, String> {
    let (name, svc, toman) = custom_quote(db, requested, gb, days, users)?;
    db.immediate(|c| {
        let old: Option<i64> = c
            .query_row("SELECT id FROM plans WHERE active=2 AND name=?1 AND toman=?2 AND gb=?3 AND days=?4 AND conns=?5 AND service=?6",
                rusqlite::params![name, toman, gb as f64, days, users, svc], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(id) = old {
            return Ok(id);
        }
        c.execute("INSERT INTO plans(name,days,gb,toman,conns,active,service,made) VALUES(?1,?2,?3,?4,?5,2,?6,?7)",
            rusqlite::params![name, days, gb as f64, toman, users, svc, crate::util::now()]).map_err(|e| e.to_string())?;
        Ok(c.last_insert_rowid())
    })
}

/// Whether a custom purchase's row still has today's price. The rows of earlier purchases stay (their orders name
/// them), and a button can carry any plan id: without this an old row was for sale at its old price for ever.
pub fn custom_good(db: &Db, service: &str, gb: f64, days: i64, users: i64, toman: i64) -> bool {
    custom_quote(db, service, gb.round() as i64, days, users).is_ok_and(|q| q.2 == toman)
}

/// The badges of the two featured plans of each service (the mini app gives them a glow)
pub const BADGE_OFFER: &str = "🔥 پرفروش";
pub const BADGE_BEST: &str = "⭐ ویژه";

/// The curated catalog (3.78): four plans a tier at fixed prices: (tier, gb, days, users, toman, badge)
pub const CURATED: [(&str, f64, i64, i64, i64, &str); 12] = [
    ("basic", 30.0, 30, 1, 90_000, ""),
    ("basic", 60.0, 30, 2, 140_000, BADGE_OFFER),
    ("basic", 120.0, 60, 2, 250_000, ""),
    ("basic", 200.0, 90, 3, 370_000, BADGE_BEST),
    ("pro", 40.0, 30, 1, 140_000, ""),
    ("pro", 80.0, 30, 2, 200_000, BADGE_OFFER),
    ("pro", 160.0, 60, 2, 360_000, ""),
    ("pro", 250.0, 90, 3, 520_000, BADGE_BEST),
    ("vip", 50.0, 30, 1, 190_000, ""),
    ("vip", 100.0, 30, 2, 270_000, BADGE_OFFER),
    ("vip", 200.0, 60, 2, 470_000, ""),
    ("vip", 300.0, 90, 3, 680_000, BADGE_BEST),
];

/// A plan of the original list
pub struct Listed {
    pub service: &'static str,
    pub name: String,
    pub days: i64,
    pub gb: f64,
    pub users: i64,
    pub toman: i64,
    pub badge: &'static str,
}

/// The original plans of every tier
pub fn standard_plans() -> Vec<Listed> {
    CURATED
        .iter()
        .map(|(service, gb, days, users, toman, badge)| Listed {
            service,
            // Persian first (a Latin tier word before the volume broke the line in Telegram); the tier is the plan's service
            name: format!("{} گیگ · {} روزه · {} کاربر", gb, days, users),
            days: *days,
            gb: *gb,
            users: *users,
            toman: *toman,
            badge,
        })
        .collect()
}

/// Puts the original plans on sale in place of every plan on sale now, in one transaction (all or nothing).
/// The plans they replace are deleted (`plans::remove`); custom purchases and upgrades stay.
/// Returns how many plans were added (0 when the transaction failed and nothing changed).
pub fn load_standard(db: &Db) -> usize {
    load(db, None)
}

/// `load_standard`, and the meta flag `flag` set in the same transaction (a load that failed leaves it unset)
fn load(db: &Db, flag: Option<&str>) -> usize {
    let list = standard_plans();
    let res = db.immediate(|c| {
        let e = |x: rusqlite::Error| x.to_string();
        crate::plans::remove(c, None)?;
        for p in &list {
            c.execute("INSERT INTO plans(name,days,gb,toman,conns,active,service,badge) VALUES(?1,?2,?3,?4,?5,1,?6,?7)",
                rusqlite::params![p.name, p.days, p.gb, p.toman, p.users, p.service, p.badge]).map_err(e)?;
        }
        if let Some(f) = flag {
            c.execute("INSERT OR REPLACE INTO settings(k,v) VALUES(?1,'1')", [f]).map_err(e)?;
        }
        Ok(list.len())
    });
    res.unwrap_or_else(|e| {
        eprintln!("plans: the original list was not loaded: {}", e);
        0
    })
}

/// The curated catalog replaces the old plans once (meta flag `CURATED_FLAG`, set only when the load
/// succeeded); after that the admin's own changes are never overwritten. True when it ran now.
pub fn curated_once(db: &Db) -> bool {
    // 3.78: the twelve plans of the three tiers replace the catalog once more (`plans_curated_v3`)
    if db.get(CURATED_FLAG) == "1" {
        return false;
    }
    load(db, Some(CURATED_FLAG)) == CURATED.len()
}

/// The most volume tiers a price list may have
const MAX_TIERS: usize = 20;

/// The meta flag of the catalog load that ran
pub const CURATED_FLAG: &str = "plans_curated_v3";

/// For the mini app: the price list and the custom purchase switch, so the page shows the price while the
/// buyer chooses
pub fn custom_json(db: &Db) -> Value {
    let mut v = pricing(db).to_json();
    v["on"] = json!(custom_on(db));
    v
}

#[cfg(test)]
#[path = "shop_tests.rs"]
mod tests;
