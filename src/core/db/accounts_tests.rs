//! A change of an account happens whole or not at all, also with another change of it at the same moment
use super::tests::temp_db;
use super::*;

/// The number of a new account is noted with it (`fresh_numbers`): an account without the note would be charged what a
/// server's Xray counted for the last holder of its number
#[test]
fn a_change_that_breaks_off_half_way_leaves_nothing_of_itself() {
    let (dir, db) = temp_db();
    let new = |name: &str, notes: &str| db.create_user(name, 1.0, 30, 1, "xray", "", notes, 0);
    let sql = |s: &str| db.exec(s, &[]).unwrap();
    sql("CREATE TRIGGER no BEFORE INSERT ON settings WHEN NEW.k='fresh_numbers' BEGIN SELECT RAISE(ABORT, 'refused'); END");
    assert!(new("ali", "").is_err());
    assert!(db.users().is_empty(), "no account without its note");
    sql("DROP TRIGGER no");
    assert_eq!(new("ali", "").unwrap().username, "ali");
    // a trial that was paid for: no longer a trial, under its new name, or as it was
    let id = new("auto-test", "trial").unwrap().id;
    let is = || db.user(id).map(|u| (u.username, u.notes)).unwrap();
    let was = (format!("USER{}-TEST", id), "trial".to_string());
    assert_eq!(is(), was);
    sql("CREATE TRIGGER no BEFORE UPDATE OF username ON users BEGIN SELECT RAISE(ABORT, 'refused'); END");
    db.promote_trial(id);
    assert_eq!(is(), was);
    sql("DROP TRIGGER no");
    db.promote_trial(id);
    assert_eq!(is(), (format!("USER{}", id), String::new()));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Two programs on one database (the panel and `kanki-panel <command>`), each adding to the same account
#[test]
fn changes_at_the_same_moment_all_count() {
    const EACH: i64 = 40;
    let (dir, db) = temp_db();
    let other = Db::open(dir.join("kanki.db").to_str().unwrap());
    let u = db
        .create_user("ali", 10.0, 30, 1, "xray", "", "", 0)
        .unwrap();
    std::thread::scope(|s| {
        for (gift, db) in [(true, &db), (false, &other), (true, &other), (false, &db)] {
            s.spawn(move || {
                for _ in 0..EACH {
                    if gift {
                        assert!(db.gift(u.id, 1, 1.0).unwrap());
                    } else {
                        db.renew_plan(u.id, 1, 1.0).unwrap();
                    }
                }
            });
        }
    });
    let is = db.user(u.id).unwrap();
    assert_eq!(is.limit_gb, 10.0 + 4.0 * EACH as f64);
    assert_eq!(is.expires_at, u.expires_at + 4 * EACH * 86_400);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A trial with an order that is not settled stays: by the account the order names, or by its buyer
#[test]
fn a_finished_trial_with_an_open_order_stays() {
    let (dir, db) = temp_db();
    let trial = |name: &str, tg: i64, exp: i64| {
        let u = db.create_user(name, 1.0, 1, 1, "xray", "", "trial", tg);
        let id = u.unwrap().id;
        db.exec("UPDATE users SET expires_at=?1 WHERE id=?2", &[&exp, &id])
            .unwrap();
        id
    };
    let keep = crate::db::TRIAL_KEEP_SECS;
    let over = now() - keep - 5;
    let (free, named, buyer) = (
        trial("a", 0, over),
        trial("b", 0, over),
        trial("c", 7, over),
    );
    let (paid, running) = (trial("d", 8, over), trial("e", 0, now() + 900));
    // (over since a moment: the app still says so to its owner)
    let fresh = trial("f", 9, now() - 5);
    let order = |tg: i64, target: i64, st: &str| {
        let sql = "INSERT INTO orders(tg_id,plan_id,kind,target,status,created) VALUES(?1,1,'renew',?2,?3,0)";
        db.exec(sql, &[&tg, &target, &st]).unwrap();
    };
    // (tg 0 is no buyer: an order of the panel holds only the account it names)
    order(0, named, "pending");
    order(7, 0, "waiting");
    order(8, paid, "done");
    let done = || {
        let mut v: Vec<i64> = db.finished_trials(keep).iter().map(|u| u.id).collect();
        v.sort();
        v
    };
    assert_eq!(done(), [free, paid]);
    db.exec("UPDATE orders SET status='rejected'", &[]).unwrap();
    assert_eq!(done(), [free, named, buyer, paid]);
    assert!(db.user(running).is_some());
    let now: Vec<i64> = db.finished_trials(0).iter().map(|u| u.id).collect();
    assert!(now.contains(&fresh) && !now.contains(&running));
    // orders that cannot be read are not «no orders»
    db.exec("ALTER TABLE orders RENAME TO away", &[]).unwrap();
    assert!(done().is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}
