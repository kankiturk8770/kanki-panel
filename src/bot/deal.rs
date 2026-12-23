//! What lowers the price of a purchase: a discount code or the first-purchase offer. The better one counts, never both, and
//! nothing on an upgrade (its price is an invoice with the running account's credit already in it).
//!
//! The price is worked out here from the plan, never taken from the customer. The order remembers what it was given
//! (`orders.deal`, `orders.pct`), and everything a code allows is asked again inside the transaction that writes the order,
//! so two orders started at the same moment cannot both take its last use.
use rusqlite::{params, Connection, OptionalExtension};

/// An unpaid order holds its code this long
const HELD_SECS: i64 = 86_400;

/// The columns of an order and of a code (forward only, each once). An order: the deal it was priced with, and what its
/// receipt is known by when it is sent again (the photo's own id, and its size). A code: `tg` = only for this customer
/// (0 = anyone), `uses_left` < 0 = no limit
pub fn migrate(c: &Connection) -> rusqlite::Result<()> {
    for (table, col, decl) in [
        ("orders", "deal", "TEXT NOT NULL DEFAULT ''"),
        ("orders", "pct", "INTEGER NOT NULL DEFAULT 0"),
        ("orders", "proof", "TEXT NOT NULL DEFAULT ''"),
        ("orders", "proof_look", "TEXT NOT NULL DEFAULT ''"),
        ("discounts", "per_user", "INTEGER NOT NULL DEFAULT 0"),
        ("discounts", "applies", "TEXT NOT NULL DEFAULT 'all'"),
        ("discounts", "tiers", "TEXT NOT NULL DEFAULT ''"),
        ("discounts", "tg", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        crate::db::add_column(c, table, col, decl)?;
    }
    c.execute_batch(
        "CREATE INDEX IF NOT EXISTS orders_deal ON orders(deal) WHERE deal<>'';
         CREATE INDEX IF NOT EXISTS orders_proof ON orders(proof) WHERE proof<>'';
         CREATE INDEX IF NOT EXISTS orders_look ON orders(proof_look) WHERE proof_look<>'';",
    )
}

/// A purchase as a code judges it
#[derive(Clone, Copy, Debug)]
pub struct Buy<'a> {
    pub tg: i64,
    /// "new" | "renew" | "upgrade"
    pub kind: &'a str,
    pub service: &'a str,
}

/// What a purchase is priced with
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Deal {
    pub pct: i64,
    /// as it is kept with the order: "" | "offer" | "code:<code>"
    pub key: String,
}

impl Deal {
    pub fn code(&self) -> &str {
        self.key.strip_prefix("code:").unwrap_or("")
    }

    /// A price in toman with the deal taken off
    pub fn off(&self, toman: i64) -> i64 {
        (toman * (100 - self.pct.clamp(0, 100)) + 50) / 100
    }
}

/// The orders that hold a use of `deal`: delivered, paid, waiting for the admin, or started a moment ago and not paid yet
fn held(c: &Connection, deal: &str, tg: Option<i64>, t: i64) -> rusqlite::Result<i64> {
    c.query_row(
        "SELECT COUNT(*) FROM orders WHERE deal=?1 AND (?2=0 OR tg_id=?2)
           AND (status IN ('done','pending','paid','approved','error') OR (status='waiting' AND created>?3))",
        params![deal, tg.unwrap_or(0), t - HELD_SECS],
        |r| r.get(0),
    )
}

/// The one deal of a purchase: its code (`code_pct`, 0 = none) or the first-purchase offer (`offer_pct`)
pub fn best(
    c: &Connection,
    b: &Buy,
    (code, code_pct): (&str, i64),
    offer_pct: i64,
    t: i64,
) -> rusqlite::Result<Deal> {
    if b.kind == "upgrade" {
        return Ok(Deal::default());
    }
    if code_pct > 0 && code_pct >= offer_pct {
        return Ok(Deal {
            pct: code_pct.min(90),
            key: format!("code:{}", code),
        });
    }
    // one offer, one purchase: a second order started next to the first does not get it too
    if offer_pct > 0 && held(c, "offer", Some(b.tg), t)? == 0 {
        return Ok(Deal {
            pct: offer_pct.min(90),
            key: "offer".into(),
        });
    }
    Ok(Deal::default())
}

/// Whether the deal is still open for this purchase
pub fn still_open(c: &Connection, d: &Deal, b: &Buy, t: i64) -> rusqlite::Result<bool> {
    match d.key.as_str() {
        "" => Ok(true),
        "offer" => Ok(held(c, "offer", Some(b.tg), t)? == 0),
        _ => {
            let code = d.code();
            let listed: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM discounts WHERE code=?1)",
                [code],
                |r| r.get(0),
            )?;
            // (a personal code is not in the shop's list: the bot asks about it itself)
            Ok(!listed || (code_pct(c, code, t)?.is_some() && refusal(c, code, b, t)?.is_none()))
        }
    }
}

/// The percent of a shop code that can be used now: it exists, has not ended, and has a use left that no open order holds
pub fn code_pct(c: &Connection, code: &str, t: i64) -> rusqlite::Result<Option<i64>> {
    let open = "SELECT COUNT(*) FROM orders WHERE deal='code:'||?1 AND status IN ('waiting','pending','paid','approved') AND created>?3";
    c.query_row(
        &format!("SELECT percent FROM discounts WHERE code=?1 AND (COALESCE(expires,0)=0 OR expires>?2) AND (uses_left<0 OR uses_left>({}))", open),
        params![code, t, t - HELD_SECS],
        |r| r.get(0),
    )
    .optional()
}

/// Why a shop code does not take this purchase, for the customer (None = it does, or it is not a shop code)
pub fn refusal(c: &Connection, code: &str, b: &Buy, t: i64) -> rusqlite::Result<Option<String>> {
    let rules: Option<(i64, String, String, i64)> = c
        .query_row(
            "SELECT per_user, applies, tiers, tg FROM discounts WHERE code=?1",
            [code],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((per_user, applies, tiers, tg)) = rules else {
        return Ok(None);
    };
    let why = if tg != 0 && tg != b.tg {
        "این کد برای یک نفر دیگر ساخته شده است."
    } else if applies == "new" && b.kind == "renew" {
        "این کد فقط برای خرید جدید است."
    } else if applies == "renew" && b.kind != "renew" {
        "این کد فقط برای تمدید است."
    } else if !tiers.is_empty() && !tiers.split(',').any(|x| x.trim() == b.service) {
        "این کد برای این سرویس نیست."
    } else if per_user > 0 && held(c, &format!("code:{}", code), Some(b.tg), t)? >= per_user {
        "شما قبلاً از این کد استفاده کرده‌اید."
    } else {
        return Ok(None);
    };
    Ok(Some(why.into()))
}

/// One use of a shop code goes with the order that was just delivered; false when the code ended meanwhile
pub fn spend(c: &Connection, code: &str, t: i64) -> rusqlite::Result<bool> {
    let n = c.execute(
        "UPDATE discounts SET uses_left=CASE WHEN uses_left>0 THEN uses_left-1 ELSE uses_left END
          WHERE code=?1 AND uses_left<>0 AND (COALESCE(expires,0)=0 OR expires>?2)",
        params![code, t],
    )?;
    Ok(n == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(app: &crate::App, tg: i64, deal: &str, status: &str) {
        app.db
            .exec("INSERT INTO orders(tg_id,plan_id,kind,method,amount,status,ref,created,deal) VALUES(?1,1,'new','card','1',?2,'',?3,?4)",
                &[&tg, &status, &crate::util::now(), &deal])
            .unwrap();
    }

    fn code(app: &crate::App, code: &str, uses: i64, rest: &str) {
        app.db
            .exec(&format!("INSERT INTO discounts(code,percent,uses_left,expires,per_user,applies,tiers,tg) VALUES(?1,20,?2,{})", rest), &[&code, &uses])
            .unwrap();
    }

    const NEW: Buy = Buy {
        tg: 7,
        kind: "new",
        service: "vip",
    };

    /// The better of the two counts, an upgrade gets nothing, and the first-purchase offer is for one order
    #[test]
    fn one_deal_a_purchase() {
        let app = crate::test_app();
        let t = crate::util::now();
        let deal = |b: &Buy, code: (&str, i64), offer| {
            app.db.with(|c| best(c, b, code, offer, t)).unwrap()
        };
        assert_eq!(deal(&NEW, ("A", 20), 15).key, "code:A");
        assert_eq!(deal(&NEW, ("A", 10), 15).key, "offer");
        assert_eq!(deal(&NEW, ("", 0), 0), Deal::default());
        let up = Buy {
            kind: "upgrade",
            ..NEW
        };
        assert_eq!(deal(&up, ("A", 20), 15), Deal::default());
        order(&app, 7, "offer", "waiting");
        assert_eq!(deal(&NEW, ("", 0), 15), Deal::default());
        assert_eq!(deal(&NEW, ("A", 20), 15).off(100_000), 80_000);
    }

    /// Every rule of a code, and its last use held by an open order
    #[test]
    fn a_code_takes_only_what_it_is_for() {
        let app = crate::test_app();
        let t = crate::util::now();
        code(&app, "ONE", 1, "0,1,'all','',0");
        code(&app, "RENEW", -1, "0,0,'renew','',0");
        code(&app, "PRO", 5, "0,0,'all','pro',0");
        code(&app, "HIS", 5, "0,0,'all','',9");
        code(&app, "OLD", 5, "10,0,'all','',0");
        let why = |code: &str, b: &Buy| app.db.with(|c| refusal(c, code, b, t)).unwrap();
        let pct = |code: &str| app.db.with(|c| code_pct(c, code, t)).unwrap();
        assert!(why("ONE", &NEW).is_none() && pct("ONE") == Some(20));
        assert!(why("RENEW", &NEW).unwrap().contains("تمدید"));
        assert!(why("PRO", &NEW).unwrap().contains("سرویس"));
        assert!(why("HIS", &NEW).unwrap().contains("یک نفر دیگر"));
        assert!(why("HIS", &Buy { tg: 9, ..NEW }).is_none());
        assert_eq!((pct("OLD"), pct("NONE")), (None, None));
        order(&app, 7, "code:ONE", "pending");
        assert_eq!(pct("ONE"), None, "its last use is held");
        assert!(why("ONE", &NEW).unwrap().contains("قبلاً"));
        let spend = |x: &str| app.db.with(|c| spend(c, x, t)).unwrap();
        assert!(spend("ONE") && !spend("ONE") && !spend("OLD"));
        assert!(spend("RENEW") && spend("RENEW"), "no limit stays no limit");
    }
}
