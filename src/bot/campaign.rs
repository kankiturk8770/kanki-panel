//! 4.1: occasion campaigns of the sales bot (Yalda, Nowruz, Black Friday, a day of one's own) and the rules of its
//! discount codes: everything that lowers a price or adds to a purchase besides the plan itself.
//!
//! A campaign is made and started only by the bot's admin and is one of three kinds:
//! - `discount`: a percent off a purchase or a renewal, by itself, without a code;
//! - `bonus`: extra volume and days on top of what is bought;
//! - `gift`: volume and days once for every account that is in use, whether it buys or not.
//!
//! Nothing here comes from the customer: the price is worked out on the server from the plan, the order remembers what
//! it was given (`orders.deal`, `orders.bonus`), and the limits (per person, in all) are checked again inside the
//! transaction that writes the order. Reductions never add up: the best single one counts.
use crate::api::err;
use crate::bot::{fact, ltr, page};
use crate::channel::{fa_datetime, jalali};
use crate::guard;
use crate::util::now;
use crate::App;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::sync::Arc;

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/api/campaigns", get(list).post(save))
        .route("/api/campaigns/:id", put(act).delete(remove))
}

/// Tehran is UTC+3:30 all year
const TZ: i64 = 12_600;
const DAY: i64 = 86_400;
/// A campaign runs at most this long, and is planned at most this far ahead
const MAX_LEN: i64 = 62 * DAY;
const MAX_AHEAD: i64 = 400 * DAY;
/// The most a campaign gives one account or purchase
const MAX_GB: f64 = 1000.0;
const MAX_DAYS: i64 = 365;
/// Messages of one round of the bot's minute (about 60 ms apart)
const PER_ROUND: usize = 300;
const PACE: std::time::Duration = std::time::Duration::from_millis(60);
/// An unpaid order holds its place in a campaign or a code this long
const HELD_SECS: i64 = DAY;

/// The tables and columns (forward only, each once)
pub fn migrate(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS campaigns(id INTEGER PRIMARY KEY AUTOINCREMENT, occasion TEXT NOT NULL, title TEXT NOT NULL,
             kind TEXT NOT NULL CHECK(kind IN ('discount','bonus','gift')), pct INTEGER NOT NULL DEFAULT 0, gb REAL NOT NULL DEFAULT 0,
             days INTEGER NOT NULL DEFAULT 0, applies TEXT NOT NULL DEFAULT 'all', tiers TEXT NOT NULL DEFAULT '',
             min_toman INTEGER NOT NULL DEFAULT 0, per_user INTEGER NOT NULL DEFAULT 1, max_uses INTEGER NOT NULL DEFAULT 0,
             starts INTEGER NOT NULL, ends INTEGER NOT NULL CHECK(ends>starts), state TEXT NOT NULL DEFAULT 'draft' CHECK(state IN ('draft','on','stopped')),
             announce TEXT NOT NULL DEFAULT '', note TEXT NOT NULL DEFAULT '', created INTEGER NOT NULL, ran INTEGER NOT NULL DEFAULT 0,
             news INTEGER NOT NULL DEFAULT 0, news_at INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE IF NOT EXISTS campaign_gifts(campaign INTEGER NOT NULL REFERENCES campaigns(id) ON DELETE CASCADE, account INTEGER NOT NULL,
             tg INTEGER NOT NULL, at INTEGER NOT NULL, told INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(campaign, account)) WITHOUT ROWID;",
    )?;
    for (table, col, decl) in [
        // what an order's price was lowered by: "code:<code>", "offer", "app", "camp:<id>" ('' = nothing), and the
        // campaign whose extra it gets on delivery (0 = none)
        ("orders", "deal", "TEXT NOT NULL DEFAULT ''"),
        ("orders", "bonus", "INTEGER NOT NULL DEFAULT 0"),
        // the percent the price was lowered by, and what its receipt is known by again: the photo's own id (or the
        // transaction), and its size
        ("orders", "pct", "INTEGER NOT NULL DEFAULT 0"),
        ("orders", "proof", "TEXT NOT NULL DEFAULT ''"),
        ("orders", "proof_look", "TEXT NOT NULL DEFAULT ''"),
        // of an account's volume and days, what was given and not paid for: never a part of an upgrade's credit
        ("users", "gift_gb", "REAL NOT NULL DEFAULT 0"),
        ("users", "gift_days", "INTEGER NOT NULL DEFAULT 0"),
        // a code's own rules; the ones from before have none
        ("discounts", "per_user", "INTEGER NOT NULL DEFAULT 0"),
        ("discounts", "min_toman", "INTEGER NOT NULL DEFAULT 0"),
        ("discounts", "applies", "TEXT NOT NULL DEFAULT 'all'"),
        ("discounts", "tiers", "TEXT NOT NULL DEFAULT ''"),
    ] {
        crate::db::add_column(c, table, col, decl)?;
    }
    c.execute_batch(
        "CREATE INDEX IF NOT EXISTS orders_deal ON orders(deal) WHERE deal<>'';
         CREATE INDEX IF NOT EXISTS orders_bonus ON orders(bonus) WHERE bonus>0;
         CREATE INDEX IF NOT EXISTS orders_proof ON orders(proof) WHERE proof<>'';
         CREATE INDEX IF NOT EXISTS orders_look ON orders(proof_look) WHERE proof_look<>'';",
    )
}

// ------------------------------------------------------------------ a campaign

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Campaign {
    pub id: i64,
    pub occasion: String,
    pub title: String,
    pub kind: String,
    pub pct: i64,
    pub gb: f64,
    pub days: i64,
    /// "all"; a purchase: "new" or "renew"; a gift: "buyers" (accounts whose owner paid at least once)
    pub applies: String,
    /// tiers it is for, comma separated ("" = every one)
    pub tiers: String,
    pub min_toman: i64,
    /// purchases of one person it counts for (0 = no limit), and in all
    pub per_user: i64,
    pub max_uses: i64,
    pub starts: i64,
    pub ends: i64,
    /// "draft" | "on" | "stopped"
    pub state: String,
    /// who hears of it: "" | "users" | "channel" | "both"
    pub announce: String,
    pub note: String,
    pub created: i64,
    /// a gift: when everyone got it
    pub ran: i64,
    /// the announcement: 0 not yet, 1 on its way, 2 done
    pub news: i64,
}

const COLS: &str = "id,occasion,title,kind,pct,gb,days,applies,tiers,min_toman,per_user,max_uses,starts,ends,state,announce,note,created,ran,news";

fn row(r: &rusqlite::Row) -> rusqlite::Result<Campaign> {
    Ok(Campaign {
        id: r.get(0)?,
        occasion: r.get(1)?,
        title: r.get(2)?,
        kind: r.get(3)?,
        pct: r.get(4)?,
        gb: r.get(5)?,
        days: r.get(6)?,
        applies: r.get(7)?,
        tiers: r.get(8)?,
        min_toman: r.get(9)?,
        per_user: r.get(10)?,
        max_uses: r.get(11)?,
        starts: r.get(12)?,
        ends: r.get(13)?,
        state: r.get(14)?,
        announce: r.get(15)?,
        note: r.get(16)?,
        created: r.get(17)?,
        ran: r.get(18)?,
        news: r.get(19)?,
    })
}

fn all(c: &Connection) -> rusqlite::Result<Vec<Campaign>> {
    let mut st = c.prepare(&format!("SELECT {} FROM campaigns ORDER BY id DESC", COLS))?;
    let v = st.query_map([], row)?.collect();
    v
}

pub fn get_one(c: &Connection, id: i64) -> rusqlite::Result<Option<Campaign>> {
    c.query_row(
        &format!("SELECT {} FROM campaigns WHERE id=?1", COLS),
        [id],
        row,
    )
    .optional()
}

/// The campaigns that are on and inside their time
fn running(c: &Connection, t: i64) -> rusqlite::Result<Vec<Campaign>> {
    let mut st = c.prepare(&format!(
        "SELECT {} FROM campaigns WHERE state='on' AND starts<=?1 AND ends>?1 ORDER BY id",
        COLS
    ))?;
    let v = st.query_map([t], row)?.collect();
    v
}

/// A purchase as a campaign or a code judges it
#[derive(Clone, Copy, Debug)]
pub struct Buy<'a> {
    pub tg: i64,
    /// "new" | "renew" | "upgrade"
    pub kind: &'a str,
    pub service: &'a str,
    pub toman: i64,
}

/// Whether the rules (what it applies to, the tiers, the smallest price) take this purchase. An upgrade never: its
/// price is an invoice with the credit of the running account already in it.
fn takes(applies: &str, tiers: &str, min_toman: i64, b: &Buy) -> bool {
    let kind = match applies {
        "new" => b.kind != "renew",
        "renew" => b.kind == "renew",
        _ => true,
    };
    let tier = tiers.is_empty() || tiers.split(',').any(|t| t.trim() == b.service);
    b.kind != "upgrade" && kind && tier && b.toman >= min_toman
}

/// The orders that hold a use (`what` = a column and its value): delivered, paid, waiting for the admin, or started a
/// moment ago and not paid yet
fn held(
    c: &Connection,
    col: &str,
    value: &dyn rusqlite::ToSql,
    tg: Option<i64>,
    t: i64,
) -> rusqlite::Result<i64> {
    c.query_row(
        &format!("SELECT COUNT(*) FROM orders WHERE {}=?1 AND (?2=0 OR tg_id=?2) AND (status IN ('done','pending','paid','approved','error') OR (status='waiting' AND created>?3))", col),
        params![value, tg.unwrap_or(0), t - HELD_SECS],
        |r| r.get(0),
    )
}

impl Campaign {
    /// "draft" | "waiting" (its time has not come) | "running" | "ended" | "stopped"
    pub fn phase(&self, t: i64) -> &'static str {
        match self.state.as_str() {
            "draft" => "draft",
            "stopped" => "stopped",
            _ if t < self.starts => "waiting",
            _ if t < self.ends => "running",
            _ => "ended",
        }
    }

    fn deal(&self) -> String {
        format!("camp:{}", self.id)
    }

    /// Whether there is a use left for this person and in all
    fn has_room(&self, c: &Connection, tg: i64, t: i64) -> rusqlite::Result<bool> {
        let used = |who: Option<i64>| {
            if self.kind == "bonus" {
                held(c, "bonus", &self.id, who, t)
            } else {
                held(c, "deal", &self.deal(), who, t)
            }
        };
        Ok((self.per_user == 0 || used(Some(tg))? < self.per_user)
            && (self.max_uses == 0 || used(None)? < self.max_uses))
    }

    /// The extra a purchase of `gb` gets: (GB, days)
    fn extra(&self, gb: f64) -> (f64, i64) {
        let part = if gb > 0.0 {
            gb * self.pct as f64 / 100.0
        } else {
            0.0
        };
        // half a gigabyte is the smallest step an account shows
        (((part + self.gb) * 2.0).round() / 2.0, self.days)
    }

    /// What it gives, in one line for the customer
    fn gives(&self) -> String {
        let mut v = vec![];
        if self.kind == "discount" {
            v.push(format!("{} تخفیف", pct(self.pct)));
        } else {
            if self.pct > 0 {
                v.push(format!("{} حجم بیشتر", pct(self.pct)));
            }
            if self.gb > 0.0 {
                v.push(format!("{} گیگ هدیه", num(self.gb)));
            }
            if self.days > 0 {
                v.push(format!("{} روز اضافه", self.days));
            }
        }
        v.join(" + ")
    }
}

/// The best running campaign of `kind` for this purchase: the most percent (then volume, then days), with a use left
pub fn best(c: &Connection, kind: &str, b: &Buy, t: i64) -> rusqlite::Result<Option<Campaign>> {
    let mut v: Vec<Campaign> = running(c, t)?
        .into_iter()
        .filter(|k| k.kind == kind && takes(&k.applies, &k.tiers, k.min_toman, b))
        .collect();
    v.sort_by(|a, b| {
        (b.pct, b.gb, b.days)
            .partial_cmp(&(a.pct, a.gb, a.days))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for k in v {
        if k.has_room(c, b.tg, t)? {
            return Ok(Some(k));
        }
    }
    Ok(None)
}

// ------------------------------------------------------------------ what one purchase gets

/// What a purchase is priced with
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Deal {
    pub pct: i64,
    /// as it is kept with the order (`orders.deal`)
    pub key: String,
    /// what the customer reads ("" for a code or the first purchase: the bot has its own words for them)
    pub title: String,
    /// the campaign that adds volume or days on delivery (0 = none), and what it adds
    pub bonus: i64,
    pub bonus_text: String,
}

/// The reductions a purchase could have besides a campaign: the percent of its code or handover, and of the
/// first-purchase offer
#[derive(Clone, Copy, Debug, Default)]
pub struct Own<'a> {
    pub code: &'a str,
    pub code_pct: i64,
    pub offer_pct: i64,
}

/// The one deal of a purchase: the best single reduction (a campaign before a code of the same size, so the code is
/// not spent), and the best extra
pub fn deal_of(c: &Connection, b: &Buy, own: &Own, t: i64) -> rusqlite::Result<Deal> {
    if b.kind == "upgrade" {
        return Ok(Deal::default());
    }
    let mut d = Deal::default();
    if let Some(k) = best(c, "discount", b, t)? {
        d.pct = k.pct;
        d.key = k.deal();
        d.title = k.title;
    }
    // one offer, one purchase: a second order started next to the first does not get it too
    if own.offer_pct > d.pct && held(c, "deal", &"offer", Some(b.tg), t)? == 0 {
        d = Deal {
            pct: own.offer_pct,
            key: "offer".into(),
            ..Default::default()
        };
    }
    if own.code_pct > d.pct {
        d = Deal {
            pct: own.code_pct,
            key: if own.code.is_empty() {
                "app".into()
            } else {
                format!("code:{}", own.code)
            },
            ..Default::default()
        };
    }
    if let Some(k) = best(c, "bonus", b, t)? {
        d.bonus = k.id;
        d.bonus_text = format!("{}: {}", k.title, k.gives());
    }
    d.pct = d.pct.clamp(0, 90);
    Ok(d)
}

/// Whether the deal is still open for this purchase, asked in the transaction that writes its order: two orders
/// started at the same moment cannot both take a last use
pub fn still_open(c: &Connection, d: &Deal, b: &Buy, t: i64) -> rusqlite::Result<bool> {
    let camp = |id: i64| -> rusqlite::Result<bool> {
        match get_one(c, id)? {
            Some(k) => Ok(k.phase(t) == "running" && k.has_room(c, b.tg, t)?),
            None => Ok(false),
        }
    };
    let price = if let Some(id) = d.key.strip_prefix("camp:").and_then(|x| x.parse().ok()) {
        camp(id)?
    } else if d.key == "offer" {
        held(c, "deal", &"offer", Some(b.tg), t)? == 0
    } else if let Some(code) = d.key.strip_prefix("code:") {
        code_rule(c, code, b, t)?.is_none()
    } else {
        true
    };
    Ok(price && (d.bonus == 0 || camp(d.bonus)?))
}

/// Why a discount code does not take this purchase, for the customer (None = it does, or it has no rules of its own)
pub fn code_rule(c: &Connection, code: &str, b: &Buy, t: i64) -> rusqlite::Result<Option<String>> {
    let rules: Option<(i64, i64, String, String)> = c
        .query_row(
            "SELECT per_user, min_toman, applies, tiers FROM discounts WHERE code=?1",
            [code],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((per_user, min, applies, tiers)) = rules else {
        return Ok(None);
    };
    if !takes(&applies, "", 0, b) {
        return Ok(Some(
            if applies == "new" {
                "این کد فقط برای خرید جدید است."
            } else {
                "این کد فقط برای تمدید است."
            }
            .into(),
        ));
    }
    if !takes("all", &tiers, 0, b) {
        return Ok(Some("این کد برای این سطح اشتراک نیست.".into()));
    }
    if b.toman < min {
        return Ok(Some(format!(
            "این کد برای خریدهای بالای {} تومان است.",
            crate::pay::grouped(min)
        )));
    }
    if per_user > 0 && held(c, "discount", &code, Some(b.tg), t)? >= per_user {
        return Ok(Some("شما قبلاً از این کد استفاده کرده‌اید.".into()));
    }
    Ok(None)
}

/// The extra of an order that was just delivered to `account`, in the delivery's own transaction. The campaign may
/// have ended since the order was placed: what was promised is given.
pub fn deliver(
    c: &Connection,
    oid: i64,
    account: i64,
    plan_gb: f64,
) -> Result<Option<(String, f64, i64)>, String> {
    let e = |e: rusqlite::Error| e.to_string();
    let id: i64 = c
        .query_row(
            "SELECT COALESCE(bonus,0) FROM orders WHERE id=?1",
            [oid],
            |r| r.get(0),
        )
        .map_err(e)?;
    let Some(k) = (if id > 0 {
        get_one(c, id).map_err(e)?
    } else {
        None
    }) else {
        return Ok(None);
    };
    let (gb, days) = k.extra(plan_gb);
    if (gb <= 0.0 && days <= 0) || !crate::db::txn::gift(c, account, days, gb)? {
        return Ok(None);
    }
    Ok(Some((k.title, gb, days)))
}

// ------------------------------------------------------------------ the occasions

/// How a day of the year is found
enum When {
    /// month and day of the Persian calendar
    Jalali(i64, i64),
    /// month and day of the Islamic calendar, worked out by its tables (the sighted moon can differ by a day)
    Hijri(i64, i64),
    Gregorian(i64, i64),
    /// the Tuesday before the last Wednesday of the Persian year
    LastTuesday,
    /// the Friday after the fourth Thursday of November
    BlackFriday,
    /// from now
    Today,
}

/// (key, name, sign, first day, how many days)
const OCCASIONS: &[(&str, &str, &str, When, i64)] = &[
    ("yalda", "شب یلدا", "🍉", When::Jalali(9, 30), 2),
    ("nowruz", "عید نوروز", "🌱", When::Jalali(1, 1), 13),
    ("chaharshanbe", "چهارشنبه‌سوری", "🔥", When::LastTuesday, 2),
    ("sizdah", "سیزده‌به‌در", "🌿", When::Jalali(1, 12), 2),
    ("mehregan", "جشن مهرگان", "🍂", When::Jalali(7, 16), 2),
    (
        "school",
        "شروع مدرسه و دانشگاه",
        "🎒",
        When::Jalali(7, 1),
        5,
    ),
    ("esfandgan", "روز عشق ایرانی", "💗", When::Jalali(12, 5), 2),
    ("fetr", "عید فطر", "🌙", When::Hijri(10, 1), 3),
    ("ghorban", "عید قربان", "🕋", When::Hijri(12, 10), 2),
    ("ghadir", "عید غدیر", "💚", When::Hijri(12, 18), 2),
    ("mother", "روز مادر و زن", "🌹", When::Hijri(6, 20), 2),
    ("father", "روز پدر و مرد", "🎩", When::Hijri(7, 13), 2),
    (
        "newyear",
        "کریسمس و سال نو میلادی",
        "🎄",
        When::Gregorian(12, 25),
        9,
    ),
    ("valentine", "ولنتاین", "❤️", When::Gregorian(2, 13), 3),
    ("blackfriday", "بلک فرایدی", "🛍", When::BlackFriday, 4),
    ("custom", "مناسبت دلخواه", "🎉", When::Today, 3),
];

fn sign(occasion: &str) -> &'static str {
    OCCASIONS
        .iter()
        .find(|o| o.0 == occasion)
        .map(|o| o.2)
        .unwrap_or("🎉")
}

/// (month, day) of the tabular Islamic calendar for a day counted from 1970-01-01
fn hijri(day: i64) -> (i64, i64) {
    // 1970-01-01 is day 492_148 of the calendar (day 0 = 1 Muharram 1)
    let n = day + 492_148;
    let cycle = n.rem_euclid(10_631);
    // years of a 30-year cycle: 354 days, 355 in the leap ones
    let year = (30 * cycle + 15).div_euclid(10_631);
    let left = cycle - (10_631 * year + 14).div_euclid(30);
    let month = (2 * left / 59).min(11);
    (month + 1, left - (59 * month + 1) / 2 + 1)
}

/// Whether the Tehran day `day` (counted from 1970-01-01) is the first of an occasion
fn is_day(w: &When, day: i64) -> bool {
    let (gy, gm, gd, ..) = crate::util::civil(day * DAY);
    let (gm, gd) = (i64::from(gm), i64::from(gd));
    // 0 = Monday (1970-01-01 was a Thursday)
    let weekday = (day + 3).rem_euclid(7);
    let j = |day: i64| {
        let (y, m, d, ..) = crate::util::civil(day * DAY);
        jalali(y, i64::from(m), i64::from(d))
    };
    match w {
        When::Jalali(m, d) => jalali(gy, gm, gd).1 == *m && jalali(gy, gm, gd).2 == *d,
        When::Gregorian(m, d) => gm == *m && gd == *d,
        When::Hijri(m, d) => hijri(day) == (*m, *d),
        // the day after is a Wednesday of this year, and the one a week later is in the next year
        When::LastTuesday => weekday == 1 && j(day + 1).0 == j(day).0 && j(day + 8).0 > j(day).0,
        When::BlackFriday => gm == 11 && weekday == 4 && (23..=29).contains(&gd),
        When::Today => false,
    }
}

/// The occasion's days that are now or come next, from midnight to midnight in Tehran
fn window(w: &When, len: i64, t: i64) -> (i64, i64) {
    let today = (t + TZ).div_euclid(DAY);
    let at = |day: i64| day * DAY - TZ;
    if matches!(w, When::Today) {
        return (t, at(today + len));
    }
    (today + 1 - len..=today + 400)
        .find(|d| is_day(w, *d))
        .map(|d| (at(d).max(t), at(d + len)))
        .unwrap_or((t, at(today + len)))
}

/// "1405/10/01" or "1405/10/01 18:30" (Persian digits too), Tehran time
fn read_date(s: &str) -> Option<i64> {
    let s = crate::bot::fa_digits(s.trim());
    let (d, time) = s.split_once(' ').unwrap_or((s.as_str(), "00:00"));
    let v: Vec<i64> = d
        .split(['/', '-'])
        .map(|x| x.parse().ok())
        .collect::<Option<_>>()?;
    let [y, m, d] = v[..] else { return None };
    let (h, mi) = time.trim().split_once(':')?;
    let (h, mi): (i64, i64) = (h.parse().ok()?, mi.parse().ok()?);
    if !(1390..=1500).contains(&y)
        || !(1..=12).contains(&m)
        || !(1..=31).contains(&d)
        || !(0..24).contains(&h)
        || !(0..60).contains(&mi)
    {
        return None;
    }
    // the Persian year y begins around 20 March of y + 621
    let from = crate::util::unix_of(y + 621, 3, 18, 0, 0, 0)? / DAY;
    let day = (from..from + 370).find(|x| {
        let (gy, gm, gd, ..) = crate::util::civil(x * DAY);
        jalali(gy, i64::from(gm), i64::from(gd)) == (y, m, d)
    })?;
    Some(day * DAY - TZ + h * 3600 + mi * 60)
}

fn write_date(t: i64) -> String {
    let (d, h) = fa_datetime(t);
    format!("{} {}", d, h)
}

// ------------------------------------------------------------------ the words

fn pct(n: i64) -> String {
    ltr(&format!("{}%", n))
}

fn num(x: f64) -> String {
    if x.fract() == 0.0 {
        format!("{}", x as i64)
    } else {
        format!("{:.1}", x)
    }
}

/// The announcement of a discount or a bonus
fn news_text(k: &Campaign) -> String {
    let mut facts = vec![fact(
        "برای",
        match k.applies.as_str() {
            "new" => "خرید اشتراک جدید",
            "renew" => "تمدید اشتراک",
            _ => "خرید و تمدید",
        },
    )];
    let tiers: Vec<&str> = k
        .tiers
        .split(',')
        .filter(|t| !t.is_empty())
        .map(crate::shop::service_name)
        .collect();
    if !tiers.is_empty() {
        facts.push(fact("سرویس", &tiers.join("، ")));
    }
    if k.min_toman > 0 {
        facts.push(fact(
            "از مبلغ",
            &format!("{} تومان", crate::pay::grouped(k.min_toman)),
        ));
    }
    if k.max_uses > 0 {
        facts.push(fact("ظرفیت", "محدود"));
    }
    facts.push(fact("تا", &ltr(&write_date(k.ends))));
    page(
        &format!("{} {}", sign(&k.occasion), crate::util::esc(&k.title)),
        &[
            &format!("🎁 <b>{}</b>", k.gives()),
            &facts.join("\n"),
            &crate::util::esc(&k.note),
            "✅ هنگام پرداخت خودش حساب می‌شود.",
        ],
    )
}

/// What the owner of a gift reads; `accounts` = their accounts as they are now (empty in the admin's preview)
fn gift_note(k: &Campaign, accounts: &str) -> String {
    // «شب یلدا مبارک»; a title of the admin's own, and a day nobody congratulates on, stay as they are
    let wish = if ["custom", "school", "blackfriday"].contains(&k.occasion.as_str()) {
        ""
    } else {
        " مبارک"
    };
    page(
        &format!(
            "{} {}{}",
            sign(&k.occasion),
            crate::util::esc(&k.title),
            wish
        ),
        &[
            &format!(
                "🎁 هدیه‌ی شما: <b>{}</b>",
                crate::bot::gift_text(k.days, k.gb)
            ),
            &crate::util::esc(&k.note),
            accounts,
        ],
    )
}

// ------------------------------------------------------------------ a gift or a discount right now (`quick.rs`)

/// What the admin asked for in the chat
pub struct Quick {
    pub gift: bool,
    /// only accounts whose owner paid at least once
    pub buyers: bool,
    pub gb: f64,
    pub days: i64,
    pub pct: i64,
    pub note: String,
}

/// Today's occasion (its key, its days' end), else a day of one's own
fn occasion_now(t: i64) -> (&'static str, &'static str, i64) {
    OCCASIONS
        .iter()
        .filter(|o| !matches!(o.3, When::Today))
        .find_map(|(key, name, _, w, len)| {
            let (a, b) = window(w, *len, t);
            (a <= t && t < b).then_some((*key, *name, b))
        })
        .unwrap_or(("custom", "هدیه‌ی ویژه", window(&When::Today, 3, t).1))
}

/// (sign, name) of today's occasion, for the admin's page
pub fn today(t: i64) -> (&'static str, String) {
    let (key, name, _) = occasion_now(t);
    (
        sign(key),
        if key == "custom" {
            "مناسبتی نیست".into()
        } else {
            name.into()
        },
    )
}

/// The campaign a quick gift or discount is, checked as one made in the mini app
fn quick_campaign(q: &Quick, t: i64) -> Result<Campaign, String> {
    let (key, name, ends) = occasion_now(t);
    let title = match (key, q.gift) {
        ("custom", false) => "تخفیف ویژه",
        _ => name,
    };
    read(
        &json!({
            "occasion": key, "title": title, "kind": if q.gift { "gift" } else { "discount" },
            "pct": q.pct, "gb": q.gb, "days": q.days, "applies": if q.buyers { "buyers" } else { "all" },
            "tiers": "", "per_user": 0, "max_uses": 0, "min_toman": 0, "note": q.note,
            // a gift is given at once; its last hour of an occasion must not end before that
            "ends": write_date(ends.max(t + 3600)), "announce": if q.gift { "" } else { "users" },
        }),
        t,
    )
}

/// The message its customers will get (Err: why it cannot be)
pub fn preview(q: &Quick, t: i64) -> Result<String, String> {
    let k = quick_campaign(q, t)?;
    Ok(if q.gift {
        gift_note(&k, "")
    } else {
        news_text(&k)
    })
}

/// How long the same gift or discount cannot be started again (a second tap on «yes»)
const TWICE_SECS: i64 = 600;

/// Makes and starts it; Err for the admin. The next `round` does the rest.
pub fn quick(app: &App, q: &Quick, t: i64) -> Result<i64, String> {
    let k = quick_campaign(q, t)?;
    app.db.immediate(|c| {
        let e = |e: rusqlite::Error| e.to_string();
        let same: bool = c
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM campaigns WHERE state='on' AND created>?1 AND kind=?2 AND applies=?3 AND gb=?4 AND days=?5 AND pct=?6)",
                params![t - TWICE_SECS, k.kind, k.applies, k.gb, k.days, k.pct],
                |r| r.get(0),
            )
            .map_err(e)?;
        if same {
            return Err("همین چند دقیقه پیش شروع شد؛ دوباره داده نمی‌شود.".into());
        }
        insert(c, &k, t, "on").map_err(e)
    })
}

/// How many accounts got a gift
pub fn given(app: &App, id: i64) -> i64 {
    app.db
        .with(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM campaign_gifts WHERE campaign=?1",
                [id],
                |r| r.get(0),
            )
        })
        .unwrap_or_else(|e| {
            eprintln!("campaigns: the gifts of {} were not counted: {}", id, e);
            0
        })
}

/// A new campaign's row
fn insert(c: &Connection, k: &Campaign, t: i64, state: &str) -> rusqlite::Result<i64> {
    c.execute("INSERT INTO campaigns(occasion,title,kind,pct,gb,days,applies,tiers,min_toman,per_user,max_uses,starts,ends,announce,note,created,state) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
        params![k.occasion, k.title, k.kind, k.pct, k.gb, k.days, k.applies, k.tiers, k.min_toman, k.per_user, k.max_uses, k.starts, k.ends, k.announce, k.note, t, state])?;
    Ok(c.last_insert_rowid())
}

// ------------------------------------------------------------------ the admin's side

/// The admin's form, checked: only what a campaign can be
fn read(b: &Value, t: i64) -> Result<Campaign, String> {
    let s = |k: &str| b[k].as_str().unwrap_or("").trim().to_string();
    let n = |k: &str| -> Result<f64, String> {
        match &b[k] {
            Value::Null => Ok(0.0),
            Value::Number(x) => x.as_f64().ok_or(()),
            Value::String(x) if x.trim().is_empty() => Ok(0.0),
            Value::String(x) => crate::bot::fa_digits(x.trim())
                .replace(',', "")
                .parse::<f64>()
                .map_err(|_| ()),
            _ => Err(()),
        }
        .ok()
        .filter(|x| x.is_finite() && *x >= 0.0)
        .ok_or_else(|| "یکی از عددها درست نیست.".to_string())
    };
    let int = |k: &str| n(k).map(|x| x.round() as i64);
    let title: String = s("title").chars().filter(|c| !c.is_control()).collect();
    if title.is_empty() || title.chars().count() > 60 {
        return Err("برای کمپین یک نام (تا 60 حرف) بنویسید.".into());
    }
    let occasion = s("occasion");
    let k = Campaign {
        occasion: if OCCASIONS.iter().any(|o| o.0 == occasion) {
            occasion
        } else {
            "custom".into()
        },
        title,
        kind: s("kind"),
        pct: int("pct")?,
        gb: (n("gb")? * 2.0).round() / 2.0,
        days: int("days")?,
        applies: s("applies"),
        tiers: s("tiers"),
        min_toman: int("min_toman")?,
        per_user: int("per_user")?,
        max_uses: int("max_uses")?,
        starts: if s("starts").is_empty() {
            t
        } else {
            read_date(&s("starts")).ok_or("تاریخ شروع را مثل 1405/10/01 بنویسید.")?
        },
        ends: read_date(&s("ends")).ok_or("تاریخ پایان را مثل 1405/10/03 بنویسید.")?,
        announce: s("announce"),
        note: s("note"),
        ..Default::default()
    };
    match k.kind.as_str() {
        "discount" if !(1..=90).contains(&k.pct) => return Err("درصد تخفیف از 1 تا 90 است.".into()),
        "bonus" if k.pct > 200 => return Err("حجم اضافه حداکثر 200 درصد حجم پلن است.".into()),
        "bonus" if k.pct == 0 && k.gb == 0.0 && k.days == 0 => {
            return Err("حجم یا روز هدیه را بنویسید.".into())
        }
        "gift" if k.gb == 0.0 && k.days == 0 => return Err("حجم یا روز هدیه را بنویسید.".into()),
        "discount" | "bonus" | "gift" => {}
        _ => return Err("نوع کمپین را انتخاب کنید.".into()),
    }
    if k.gb > MAX_GB || k.days > MAX_DAYS {
        return Err(format!(
            "حداکثر هدیه {} گیگ و {} روز است.",
            MAX_GB, MAX_DAYS
        ));
    }
    let applies: &[&str] = if k.kind == "gift" {
        &["all", "buyers"]
    } else {
        &["all", "new", "renew"]
    };
    if !applies.contains(&k.applies.as_str()) {
        return Err("انتخاب کنید کمپین برای چه کسانی است.".into());
    }
    if !k.tiers.is_empty()
        && !k
            .tiers
            .split(',')
            .all(|x| crate::access::TIERS.iter().any(|t| t.as_str() == x))
    {
        return Err("سطح اشتراک درست نیست.".into());
    }
    if !["", "users", "channel", "both"].contains(&k.announce.as_str())
        || k.note.chars().count() > 600
        || k.per_user > 100
        || k.max_uses > 1_000_000
        || k.min_toman > 1_000_000_000
    {
        return Err("یکی از مقدارها بیش از اندازه است.".into());
    }
    if k.ends <= t || k.ends <= k.starts {
        return Err("پایان کمپین باید بعد از شروع و بعد از الان باشد.".into());
    }
    if k.ends - k.starts.max(t) > MAX_LEN || k.starts - t > MAX_AHEAD {
        return Err(format!("کمپین حداکثر {} روز است.", MAX_LEN / DAY));
    }
    Ok(k)
}

fn internal(e: impl std::fmt::Display) -> Response {
    eprintln!("campaigns: {}", e);
    err(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
}

/// How many accounts a gift would reach now: (in use, of them with an owner who paid)
pub fn reach(app: &App) -> (usize, usize) {
    let paid = buyers(app);
    let v: Vec<crate::db::User> = app
        .db
        .users()
        .into_iter()
        .filter(|u| u.enabled && u.notes != "trial" && !u.expired())
        .collect();
    (
        v.len(),
        v.iter().filter(|u| paid.contains(&u.tg_id)).count(),
    )
}

fn buyers(app: &App) -> std::collections::HashSet<i64> {
    app.db
        .rows(
            "SELECT DISTINCT tg_id FROM orders WHERE status='done' AND tg_id<>0",
            [],
            |r| r.get(0),
        )
        .unwrap_or_else(|e| {
            eprintln!("campaigns: the buyers were not read: {}", e);
            vec![]
        })
        .into_iter()
        .collect()
}

/// GET /api/campaigns: every campaign with how it is doing, the occasions with their next days, and whom a gift reaches
async fn list(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    let t = now();
    let rows = app.db.with(|c| -> rusqlite::Result<Vec<Value>> {
        let mut out = vec![];
        for k in all(c)? {
            let used: i64 = if k.kind == "gift" {
                c.query_row(
                    "SELECT COUNT(*) FROM campaign_gifts WHERE campaign=?1",
                    [k.id],
                    |r| r.get(0),
                )?
            } else {
                let (col, v) = if k.kind == "bonus" {
                    ("bonus", rusqlite::types::Value::Integer(k.id))
                } else {
                    ("deal", rusqlite::types::Value::Text(k.deal()))
                };
                c.query_row(
                    &format!(
                        "SELECT COUNT(*) FROM orders WHERE {}=?1 AND status='done'",
                        col
                    ),
                    [v],
                    |r| r.get(0),
                )?
            };
            let mut v = serde_json::to_value(&k).unwrap_or(Value::Null);
            v["phase"] = json!(k.phase(t));
            v["starts_fa"] = json!(write_date(k.starts));
            v["ends_fa"] = json!(write_date(k.ends));
            v["used"] = json!(used);
            v["gives"] = json!(k.gives());
            v["sign"] = json!(sign(&k.occasion));
            out.push(v);
        }
        Ok(out)
    });
    let rows = match rows {
        Ok(v) => v,
        Err(e) => return internal(e),
    };
    let occasions: Vec<Value> = OCCASIONS
        .iter()
        .map(|(key, name, sign, w, len)| {
            let (a, b) = window(w, *len, t);
            json!({ "key": key, "name": name, "sign": sign, "starts": a, "ends": b, "starts_fa": write_date(a), "ends_fa": write_date(b),
                "now": a <= t, "about": matches!(w, When::Hijri(..)) })
        })
        .collect();
    let (every, paid) = reach(&app);
    Json(json!({ "list": rows, "occasions": occasions, "reach": { "all": every, "buyers": paid }, "now_fa": write_date(t) })).into_response()
}

/// POST /api/campaigns: a new draft, or (`id`) a change of one that is not running
async fn save(State(app): State<Arc<App>>, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "settings");
    let t = now();
    let k = match read(&b, t) {
        Ok(k) => k,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    let id = b["id"].as_i64().unwrap_or(0);
    let r = app.db.immediate(|c| {
        let e = |e: rusqlite::Error| e.to_string();
        if id > 0 {
            let old = get_one(c, id).map_err(e)?.ok_or("این کمپین پیدا نشد.")?;
            if old.phase(t) == "running" || old.ran > 0 || used_by_orders(c, &old).map_err(e)? {
                return Err("کمپینی که اجرا شده عوض نمی‌شود؛ یکی تازه بسازید.".into());
            }
            c.execute("UPDATE campaigns SET occasion=?1,title=?2,kind=?3,pct=?4,gb=?5,days=?6,applies=?7,tiers=?8,min_toman=?9,per_user=?10,max_uses=?11,starts=?12,ends=?13,announce=?14,note=?15,state='draft',news=0,news_at=0 WHERE id=?16",
                params![k.occasion, k.title, k.kind, k.pct, k.gb, k.days, k.applies, k.tiers, k.min_toman, k.per_user, k.max_uses, k.starts, k.ends, k.announce, k.note, id]).map_err(e)?;
            Ok(id)
        } else {
            insert(c, &k, t, "draft").map_err(e)
        }
    });
    match r {
        Ok(id) => Json(json!({ "ok": true, "id": id })).into_response(),
        Err(e) => err(StatusCode::CONFLICT, &e),
    }
}

/// Whether an order was priced with this campaign or waits for its extra
fn used_by_orders(c: &Connection, k: &Campaign) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM orders WHERE deal=?1 OR bonus=?2)",
        params![k.deal(), k.id],
        |r| r.get(0),
    )
}

/// PUT /api/campaigns/:id {act: "start" | "stop"}: switched on (it begins at its time) or off at once
async fn act(
    State(app): State<Arc<App>>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "settings");
    let t = now();
    let start = match b["act"].as_str() {
        Some("start") => true,
        Some("stop") => false,
        _ => return err(StatusCode::BAD_REQUEST, "act: start or stop"),
    };
    let r = app.db.immediate(|c| {
        let e = |e: rusqlite::Error| e.to_string();
        let k = get_one(c, id).map_err(e)?.ok_or("این کمپین پیدا نشد.")?;
        if start && k.ends <= t {
            return Err("زمان این کمپین گذشته است؛ تاریخش را عوض کنید.".into());
        }
        if start && k.ran > 0 {
            return Err(
                "این هدیه یک بار داده شده است؛ برای هدیه‌ی دوباره کمپین تازه بسازید.".into(),
            );
        }
        c.execute(
            "UPDATE campaigns SET state=?1 WHERE id=?2",
            params![if start { "on" } else { "stopped" }, id],
        )
        .map_err(e)?;
        Ok(k)
    });
    match r {
        Ok(k) => {
            eprintln!(
                "campaigns: {} ({}) {}",
                id,
                k.kind,
                if start { "started" } else { "stopped" }
            );
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => err(StatusCode::CONFLICT, &e),
    }
}

/// DELETE /api/campaigns/:id: one that never ran; a used one stays in the list, stopped
async fn remove(State(app): State<Arc<App>>, h: HeaderMap, Path(id): Path<i64>) -> Response {
    guard!(app, h, "settings");
    let r = app.db.immediate(|c| {
        let e = |e: rusqlite::Error| e.to_string();
        let k = get_one(c, id).map_err(e)?.ok_or("این کمپین پیدا نشد.")?;
        if k.phase(now()) == "running" {
            return Err("اول کمپین را متوقف کنید.".to_string());
        }
        // an order that still waits for its extra must find it on delivery
        let waits: bool = c
            .query_row("SELECT EXISTS(SELECT 1 FROM orders WHERE (deal=?1 OR bonus=?2) AND status IN ('waiting','pending','paid','approved','error'))", params![k.deal(), k.id], |r| r.get(0))
            .map_err(e)?;
        if waits {
            return Err("هنوز سفارش بازی از این کمپین هست؛ بعد از تعیین تکلیف آن حذفش کنید.".into());
        }
        c.execute("DELETE FROM campaign_gifts WHERE campaign=?1", [id])
            .map_err(e)?;
        c.execute("DELETE FROM campaigns WHERE id=?1", [id])
            .map_err(e)
    });
    match r {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::CONFLICT, &e),
    }
}

/// The campaigns a customer sees in the shop: the running ones that change a purchase
pub fn shown(app: &App, t: i64) -> Vec<Value> {
    app.db
        .with(|c| running(c, t))
        .unwrap_or_else(|e| {
            eprintln!("campaigns: not read: {}", e);
            vec![]
        })
        .into_iter()
        .filter(|k| k.kind != "gift")
        .map(|k| json!({ "title": k.title, "sign": sign(&k.occasion), "gives": k.gives(), "applies": k.applies, "ends_fa": write_date(k.ends) }))
        .collect()
}

// ------------------------------------------------------------------ the bot's minute

/// One account's gift, once: its row and the gift in one transaction
fn give(app: &App, k: &Campaign, account: i64, tg: i64, t: i64) -> Result<bool, String> {
    app.db.immediate(|c| {
        let new = c
            .execute(
                "INSERT OR IGNORE INTO campaign_gifts(campaign,account,tg,at) VALUES(?1,?2,?3,?4)",
                params![k.id, account, tg, t],
            )
            .map_err(|e| e.to_string())?
            == 1;
        if !new {
            return Ok(false);
        }
        if crate::db::txn::gift(c, account, k.days, k.gb)? {
            return Ok(true);
        }
        // an account the gift cannot grow (no end and no limit): nothing to tell its owner
        c.execute(
            "UPDATE campaign_gifts SET told=1 WHERE campaign=?1 AND account=?2",
            params![k.id, account],
        )
        .map_err(|e| e.to_string())?;
        Ok(false)
    })
}

/// Every minute: the gifts whose time has come, the messages of those who got one, and the announcements. Each step
/// goes on where it stopped when the panel restarts in the middle: no account gets a gift twice, and nobody a message
/// twice.
pub(crate) async fn round(app: &Arc<App>, bot: &crate::bot::Bot) {
    // one at a time: the bot's minute and an admin's «now» together would tell people twice
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    let t = now();
    let on = match app.db.with(|c| running(c, t)) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("campaigns: not read: {}", e);
            return;
        }
    };
    for k in on.iter().filter(|k| k.kind == "gift" && k.ran == 0) {
        let paid = buyers(app);
        let mut given = 0;
        let mut whole = true;
        for u in bot.gift_targets(k.days, k.gb) {
            let wanted = (k.applies != "buyers" || paid.contains(&u.tg_id))
                && (k.tiers.is_empty() || k.tiers.split(',').any(|x| x == u.tier().as_str()));
            if !wanted {
                continue;
            }
            match give(app, k, u.id, u.tg_id, t) {
                Ok(true) => given += 1,
                Ok(false) => {}
                Err(e) => {
                    // the next minute tries the rest again
                    eprintln!("campaigns: gift {} to account {}: {}", k.id, u.id, e);
                    whole = false;
                }
            }
        }
        if whole {
            if let Err(e) = app
                .db
                .exec("UPDATE campaigns SET ran=?1 WHERE id=?2", &[&t, &k.id])
            {
                eprintln!("campaigns: {} not marked as given: {}", k.id, e);
            }
        }
        if given > 0 {
            let a = app.clone();
            tokio::spawn(async move { crate::sync::sync_all(&a).await });
        }
        bot.notify_admins_pub(
            &format!(
                "{} <b>{}</b>\n\n▫️ هدیه: <b>{}</b>\n▫️ اشتراک‌ها: <b>{}</b>",
                sign(&k.occasion),
                crate::util::esc(&k.title),
                k.gives(),
                given
            ),
            None,
        )
        .await;
    }
    let mut left = PER_ROUND;
    tell_gifts(app, bot, &mut left).await;
    for k in on.iter().filter(|k| !k.announce.is_empty() && k.news < 2) {
        announce(app, bot, k, &mut left).await;
    }
}

/// The owners of the accounts that got a gift hear of it, each once
async fn tell_gifts(app: &Arc<App>, bot: &crate::bot::Bot, left: &mut usize) {
    let rows: Vec<(i64, i64)> = match app.db.rows(
        "SELECT DISTINCT g.campaign, g.tg FROM campaign_gifts g WHERE g.told=0 AND g.tg>0 ORDER BY g.campaign, g.tg LIMIT ?1",
        [*left as i64],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("campaigns: the gifts to tell were not read: {}", e);
            return;
        }
    };
    for (id, tg) in rows {
        // marked first: a message that cannot be marked as sent would go again every minute
        if let Err(e) = app.db.exec(
            "UPDATE campaign_gifts SET told=1 WHERE campaign=?1 AND tg=?2",
            &[&id, &tg],
        ) {
            eprintln!("campaigns: {}", e);
            return;
        }
        let Ok(Some(k)) = app.db.with(|c| get_one(c, id)) else {
            continue;
        };
        *left = left.saturating_sub(1);
        let accounts: Vec<String> = app
            .db
            .users_of_tg(tg)
            .iter()
            .filter(|u| u.enabled && u.notes != "trial" && !u.expired())
            .map(|u| bot.left_facts(u))
            .collect();
        bot.campaign_note(tg, &gift_note(&k, &accounts.join("\n\n")), true)
            .await;
        tokio::time::sleep(PACE).await;
    }
}

/// The announcement: the channel once, then the bot's customers in the order of their ids, as many as a round allows
async fn announce(app: &Arc<App>, bot: &crate::bot::Bot, k: &Campaign, left: &mut usize) {
    let set = |sql: &str, p: &[&dyn rusqlite::ToSql]| match app.db.exec(sql, p) {
        Ok(n) => n == 1,
        Err(e) => {
            eprintln!("campaigns: {}", e);
            false
        }
    };
    let text = if k.kind == "gift" {
        gift_note(k, "")
    } else {
        news_text(k)
    };
    if k.news == 0 {
        if !set(
            "UPDATE campaigns SET news=1 WHERE id=?1 AND news=0",
            &[&k.id],
        ) {
            return;
        }
        if matches!(k.announce.as_str(), "channel" | "both") {
            if let Err(e) = crate::channel::send_to_channel(app, &text).await {
                bot.notify_admins_pub(
                    &format!(
                        "⚠️ کمپین «{}» در کانال اعلام نشد: {}",
                        crate::util::esc(&k.title),
                        crate::util::esc(&e)
                    ),
                    None,
                )
                .await;
            }
        }
    }
    // (a gift tells its own receivers)
    if matches!(k.announce.as_str(), "users" | "both") && k.kind != "gift" {
        let ids: Vec<i64> = match app.db.rows(
            "SELECT tg_id FROM bot_users WHERE blocked=0 AND tg_id>(SELECT news_at FROM campaigns WHERE id=?1) ORDER BY tg_id LIMIT ?2",
            [k.id, *left as i64],
            |r| r.get(0),
        ) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("campaigns: the customers were not read: {}", e);
                return;
            }
        };
        let full = ids.len() >= *left;
        for tg in ids {
            if !set("UPDATE campaigns SET news_at=?1 WHERE id=?2", &[&tg, &k.id]) {
                return;
            }
            *left = left.saturating_sub(1);
            bot.campaign_note(tg, &text, false).await;
            tokio::time::sleep(PACE).await;
        }
        if full {
            return;
        }
    }
    set("UPDATE campaigns SET news=2 WHERE id=?1", &[&k.id]);
}

#[cfg(test)]
#[path = "campaign_tests.rs"]
mod tests;
