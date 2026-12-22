//! 4.0: a deleted plan is really deleted. What a finished purchase still needs of its plan (its name in the customer's
//! orders, its price and days for the credit of an upgrade) is kept with the purchase itself, so the plan can go. Only a
//! purchase that is still open (waiting for a payment or for the admin) holds its plan back: it is marked `GONE`, is
//! listed nowhere, and goes as soon as that purchase is over.
//!
//! `plans.active`: 1 on sale, 0 taken off sale by the admin (listed, can come back), 2 a custom purchase or an upgrade
//! invoice (never listed), 3 deleted, waiting for its open purchases.
use rusqlite::Connection;

/// `plans.active` of a deleted plan an open purchase still points at
pub const GONE: i64 = 3;
/// The plans of purchases that are not over yet
const OPEN: &str = "SELECT plan_id FROM orders WHERE plan_id IS NOT NULL AND COALESCE(status,'') NOT IN ('done','rejected','failed','expired')
    UNION SELECT plan_id FROM app_orders WHERE status<>'paid' UNION SELECT plan_id FROM app_intents WHERE used=0";
/// What a purchase keeps of its plan, read back with `was`
const SNAPSHOT: &str = "json_object('name',COALESCE(p.name,''),'days',COALESCE(p.days,0),'gb',COALESCE(p.gb,0),'toman',COALESCE(p.toman,0),
    'old_toman',COALESCE(p.old_toman,0),'category',COALESCE(p.category,''),'service',COALESCE(p.service,'vip'))";

/// The column that holds it
pub fn migrate(c: &Connection) -> rusqlite::Result<()> {
    crate::db::add_column(c, "orders", "plan_was", "TEXT NOT NULL DEFAULT ''")?;
    crate::db::add_column(c, "app_orders", "plan_was", "TEXT NOT NULL DEFAULT ''")
}

/// SQL for field `f` of the plan of purchase `o`: the plan's own (`p`, LEFT JOINed) or, when it was deleted, what the
/// purchase kept of it
pub fn was(o: &str, f: &str) -> String {
    format!(
        "COALESCE(p.{f}, json_extract(NULLIF({o}.plan_was,''),'$.{f}'))",
        o = o,
        f = f
    )
}

/// Deletes the plans the admin lists (one, or all of them); never a custom purchase or an upgrade invoice. Returns how
/// many it took away.
pub fn remove(c: &Connection, only: Option<i64>) -> Result<usize, String> {
    let n = c
        .execute(
            "UPDATE plans SET active=?1 WHERE COALESCE(active,1) IN (0,1) AND (?2 IS NULL OR id=?2)",
            rusqlite::params![GONE, only],
        )
        .map_err(|e| e.to_string())?;
    purge(c)?;
    Ok(n)
}

/// Deletes the plans marked `GONE` that no open purchase needs any more. Returns how many.
pub fn purge(c: &Connection) -> Result<usize, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let free = format!(
        "SELECT id FROM plans WHERE active={} AND id NOT IN ({})",
        GONE, OPEN
    );
    for t in ["orders", "app_orders"] {
        c.execute(
            &format!(
                "UPDATE {t} SET plan_was=(SELECT {s} FROM plans p WHERE p.id={t}.plan_id) WHERE plan_was='' AND plan_id IN ({free})",
                t = t,
                s = SNAPSHOT,
                free = free
            ),
            [],
        )
        .map_err(e)?;
    }
    c.execute(&format!("DELETE FROM plans WHERE id IN ({})", free), [])
        .map_err(e)
}

/// Once (4.0): the plans older versions only hid when they were deleted or replaced go for real
pub fn purge_hidden_once(db: &crate::db::Db) {
    const FLAG: &str = "mig_400_plans";
    if db.get(FLAG) == "1" {
        return;
    }
    let r = db.immediate(|c| {
        c.execute("UPDATE plans SET active=?1 WHERE active=0", [GONE])
            .map_err(|e| e.to_string())?;
        purge(c)
    });
    match r {
        Ok(n) => {
            db.set(FLAG, "1");
            if n > 0 {
                eprintln!("plans: {} deleted or replaced plans are gone for good", n);
            }
        }
        Err(e) => eprintln!(
            "plans: old plans not removed (tried again on the next start): {}",
            e
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(db: &crate::db::Db, name: &str, active: i64) -> i64 {
        db.exec("INSERT INTO plans(name,days,gb,toman,usd,conns,active,service) VALUES(?1,30,10,100000,0,1,?2,'pro')", &[&name, &active]).unwrap();
        db.count("SELECT MAX(id) FROM plans")
    }

    fn order(db: &crate::db::Db, pid: Option<i64>, status: &str) {
        db.exec("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created) VALUES(1,?1,'new',7,'card','90000',?2,'','',0)", &[&pid, &status]).unwrap();
    }

    fn names(db: &crate::db::Db) -> Vec<(String, i64)> {
        db.rows("SELECT name,active FROM plans ORDER BY id", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap()
    }

    #[test]
    fn a_deleted_plan_is_gone_and_its_purchases_keep_what_they_need() {
        let app = crate::test_app();
        let db = &app.db;
        db.exec("DELETE FROM plans", &[]).unwrap();
        let (sold, open) = (plan(db, "sold", 1), plan(db, "open", 1));
        plan(db, "free", 0);
        let custom = plan(db, "custom", 2);
        order(db, Some(sold), "done");
        order(db, Some(open), "pending");
        // an order with no plan must not make `NOT IN` match nothing
        order(db, None, "pending");
        assert_eq!(db.immediate(|c| remove(c, None)).unwrap(), 3);
        assert_eq!(
            names(db),
            vec![("open".to_string(), GONE), ("custom".to_string(), 2)]
        );
        let q = format!(
            "SELECT {}, {} FROM orders o LEFT JOIN plans p ON p.id=o.plan_id WHERE o.status='done'",
            was("o", "name"),
            was("o", "toman")
        );
        let got: Vec<(String, i64)> = db.rows(&q, [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(got, vec![("sold".to_string(), 100000)]);
        // the open purchase is approved: its plan goes with the next clean-up, its name stays with the order
        db.exec("UPDATE orders SET status='done' WHERE plan_id=?1", &[&open])
            .unwrap();
        assert_eq!(db.immediate(purge).unwrap(), 1);
        assert_eq!(names(db), vec![("custom".to_string(), 2)]);
        // a custom purchase is never deleted here, and one that does not exist is no success
        assert_eq!(db.immediate(|c| remove(c, Some(custom))).unwrap(), 0);
        assert_eq!(db.immediate(|c| remove(c, Some(sold))).unwrap(), 0);
    }

    #[test]
    fn plans_hidden_by_older_versions_go_once() {
        let app = crate::test_app();
        let db = &app.db;
        db.exec("DELETE FROM plans", &[]).unwrap();
        db.set("mig_400_plans", "");
        plan(db, "old", 0);
        plan(db, "now", 1);
        purge_hidden_once(db);
        assert_eq!(names(db), vec![("now".to_string(), 1)]);
        // from now on a plan taken off sale is only that
        plan(db, "paused", 0);
        purge_hidden_once(db);
        assert_eq!(names(db).len(), 2);
    }
}
