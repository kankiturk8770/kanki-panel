use super::*;

/// 3.82: every account that exists when `users.strict` arrives keeps what it has (0); every account made after
/// is strict (1, the column's default); the old plan names with a Latin tier word before the volume are renamed
/// Persian first, once (the admin's own names stay)
#[test]
fn the_strict_column_keeps_old_accounts_and_plan_names_are_cleaned_once() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch("CREATE TABLE users(id INTEGER PRIMARY KEY, username TEXT, protocols TEXT);
            CREATE TABLE settings(k TEXT PRIMARY KEY, v TEXT);
            CREATE TABLE plans(id INTEGER PRIMARY KEY, name TEXT);
            INSERT INTO users(username, protocols) VALUES('oldpro','xray,hy2,awg,wg'),('oldvip','xray,hy2,awg,wg,dns');
            INSERT INTO plans(name) VALUES('BASIC · 30 گیگ · 30 روزه · 1 کاربر'),('دلخواه VIP · 25 گیگ · 30 روزه'),('Std'),('PRO · 40 گیگ · 30 روزه · 1 کاربر'),('VIP Gold');").unwrap();
    migrate_strict(&c).unwrap();
    let strict = |name: &str| {
        c.query_row("SELECT strict FROM users WHERE username=?1", [name], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    assert_eq!((strict("oldpro"), strict("oldvip")), (0, 0));
    c.execute(
        "INSERT INTO users(username, protocols) VALUES('newpro','awg,wg')",
        [],
    )
    .unwrap();
    assert_eq!(strict("newpro"), 1);
    let names: Vec<String> = c
        .prepare("SELECT name FROM plans ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|x| x.unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "30 گیگ · 30 روزه · 1 کاربر",
            "دلخواه 25 گیگ · 30 روزه",
            "Std",
            "40 گیگ · 30 روزه · 1 کاربر",
            "VIP Gold"
        ]
    );
    // once: a name the admin writes later in the old shape stays, and a second run changes no account
    c.execute(
        "UPDATE plans SET name='BASIC · 99 گیگ · 30 روزه · 1 کاربر' WHERE id=3",
        [],
    )
    .unwrap();
    migrate_strict(&c).unwrap();
    assert_eq!(
        c.query_row("SELECT name FROM plans WHERE id=3", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "BASIC · 99 گیگ · 30 روزه · 1 کاربر"
    );
    assert_eq!((strict("oldpro"), strict("newpro")), (0, 1));
    assert_eq!(clean_plan_name("30 گیگ · 30 روزه · 1 کاربر"), None);
}

pub(super) fn temp_db() -> (std::path::PathBuf, Db) {
    let dir = std::env::temp_dir().join(format!("kanki-db-test-{}", crate::util::rand_token(8)));
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(dir.join("kanki.db").to_str().unwrap());
    (dir, db)
}

#[test]
fn peer_addresses_stay_and_never_repeat() {
    // the addresses existing users have today
    assert_eq!(peer_ip("10.66", 1).unwrap(), "10.66.0.3");
    assert_eq!(peer_ip("10.66", 251).unwrap(), "10.66.1.3");
    assert_eq!(peer_ip("10.67", 62499).unwrap(), "10.67.249.251");
    // bigger numbers: inside the same /16, never one of the old addresses
    let mut seen = std::collections::HashSet::new();
    for id in 0..64024 {
        let ip = peer_ip("10.66", id).unwrap();
        assert!(ip != "10.66.0.1" && !ip.ends_with(".255.255"), "{}", ip);
        assert!(seen.insert(ip.clone()), "{} repeats", ip);
    }
    assert_eq!(peer_ip("10.66", 62500).unwrap(), "10.66.250.1");
    assert!(peer_ip("10.66", 64024).is_none());
}

/// 3.78: a database from before the three tiers: plans and the default tier renamed in place (the orders keep
/// their plans), every server takes every tier, every account keeps every core it had
#[test]
fn an_old_database_moves_to_the_three_tiers_without_losing_anything() {
    let (dir, db) = temp_db();
    db.exec("INSERT INTO plans(name,days,gb,toman,service) VALUES('v',30,10,1000,'v2ray'),('g',30,10,2000,'game'),('x',30,10,3000,'vip')", &[]).unwrap();
    db.exec(
        "INSERT INTO orders(tg_id,plan_id,kind,status,created) VALUES(1,2,'new','done',0)",
        &[],
    )
    .unwrap();
    db.exec(
        "INSERT INTO nodes(id,name,address,endpoint,token) VALUES('n1','DE','https://x','','t')",
        &[],
    )
    .unwrap();
    db.exec("UPDATE nodes SET allowed_tiers=''", &[]).unwrap();
    db.set("default_tier", "gaming");
    let g = db
        .create_user("oldg", 10.0, 30, 1, "awg,wg,dns", "", "", 0)
        .unwrap();
    let v = db
        .create_user("oldv", 10.0, 30, 1, "xray,hy2,awg", "", "", 0)
        .unwrap();
    db.exec("UPDATE users SET tier='gaming' WHERE id=?1", &[&g.id])
        .unwrap();
    db.exec("UPDATE users SET tier='v2ray' WHERE id=?1", &[&v.id])
        .unwrap();
    drop(db);
    let db = Db::open(dir.join("kanki.db").to_str().unwrap());
    let svc: Vec<String> = db.with(|c| {
        let mut s = c.prepare("SELECT service FROM plans ORDER BY id").unwrap();
        let v = s
            .query_map([], |r| r.get(0))
            .unwrap()
            .filter_map(|x| x.ok())
            .collect();
        v
    });
    assert_eq!(svc, vec!["basic", "pro", "vip"]);
    let plan_of_order: i64 = db.with(|c| {
        c.query_row("SELECT plan_id FROM orders", [], |r| r.get(0))
            .unwrap()
    });
    assert_eq!(plan_of_order, 2);
    assert_eq!(db.get("default_tier"), "pro");
    assert_eq!(db.node("n1").unwrap().allowed_tiers, "basic,pro,vip");
    let (g2, v2) = (db.user(g.id).unwrap(), db.user(v.id).unwrap());
    // 4.0: a retired name (Kanki DNS) is no core: it lifts nobody
    assert_eq!(
        (g2.tier_raw.as_str(), g2.protocols.as_str()),
        ("pro", "awg,wg,dns")
    );
    assert_eq!(
        (v2.tier_raw.as_str(), v2.protocols.as_str()),
        ("pro", "xray,hy2,awg")
    );
    // opening it again changes nothing more
    drop(db);
    let db = Db::open(dir.join("kanki.db").to_str().unwrap());
    assert_eq!(
        (
            db.user(g.id).unwrap().tier_raw,
            db.user(v.id).unwrap().tier_raw
        ),
        ("pro".to_string(), "pro".to_string())
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn plan_services() {
    let (dir, db) = temp_db();
    // a plan made before 3.26 sells the full service
    db.exec(
        "INSERT INTO plans(name,days,gb,toman) VALUES('old',30,10,1000)",
        &[],
    )
    .unwrap();
    let s: String = db.with(|c| {
        c.query_row("SELECT service FROM plans WHERE name='old'", [], |r| {
            r.get(0)
        })
        .unwrap()
    });
    assert_eq!(s, "vip");
    // 3.70: vip is every core, whatever the «New user» defaults say
    assert_eq!(db.service_protocols("vip"), "xray,hy2,awg,wg");
    // 3.78: basic = Xray (+ Hysteria2); the names before 3.78 read as their tier
    assert_eq!(db.service_protocols("basic"), "xray,hy2");
    assert_eq!(db.service_protocols("v2ray"), "xray,hy2");
    db.set("v2ray_protocols", "xray,hy2,wg");
    assert_eq!(db.service_protocols("basic"), "xray,hy2");
    db.set("v2ray_protocols", "wg");
    assert_eq!(db.service_protocols("basic"), "xray");
    db.set("v2ray_protocols", "xray,hy2");
    let u = db
        .create_user("v2u", 10.0, 30, 1, "xray", "", "", 0)
        .unwrap();
    assert_eq!(
        (u.service(), u.tier()),
        ("basic", crate::access::Tier::Basic)
    );
    let u = db.create_user("hy", 10.0, 30, 1, "hy2", "", "", 0).unwrap();
    assert_eq!(u.service(), "basic");
    // pro = AmneziaWG and WireGuard only (no V2Ray)
    assert_eq!(db.service_protocols("pro"), "awg,wg");
    assert_eq!(db.service_protocols("game"), "awg,wg");
    let u = db
        .create_user("gm", 10.0, 30, 1, "wg,awg", "", "", 0)
        .unwrap();
    assert_eq!(u.service(), "pro");
    let u = db
        .create_user("gm2", 10.0, 30, 1, "xray,hy2,awg", "", "", 0)
        .unwrap();
    assert_eq!(u.service(), "pro");
    // a protocol outside PRO (a retired one, before its cleanup ran) reads vip, and so does nothing at all
    let u = db
        .create_user("vipu", 10.0, 30, 1, "wg,awg,hy2,dns,xray", "", "", 0)
        .unwrap();
    assert_eq!(u.service(), "vip");
    let u = db.create_user("none", 10.0, 30, 1, "", "", "", 0).unwrap();
    assert_eq!(u.service(), "vip");
    let u = db
        .create_user("dn", 10.0, 30, 1, "xray,dns", "", "", 0)
        .unwrap();
    assert_eq!(u.service(), "vip");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn renewal_with_a_plan() {
    let (dir, db) = temp_db();
    // unlimited volume, limited plan: the plan's GB on top of what was used
    let u = db.create_user("a", 0.0, 30, 1, "wg", "", "", 0).unwrap();
    db.exec(
        "UPDATE users SET used_bytes=?1 WHERE id=?2",
        &[&(50i64 * 1024 * 1024 * 1024), &u.id],
    )
    .unwrap();
    db.renew_plan(u.id, 30, 20.0).unwrap();
    let v = db.user(u.id).unwrap();
    assert!((v.limit_gb - (v.used_gb() + 20.0)).abs() < 0.01 && !v.over_quota());
    // a plan with 0 GB and 0 days: unlimited volume and no end date
    db.renew_plan(u.id, 0, 0.0).unwrap();
    let v = db.user(u.id).unwrap();
    assert_eq!((v.limit_gb, v.expires_at), (0.0, 0));
    // extend keeps 0 as "add nothing"
    let w = db.create_user("b", 10.0, 30, 1, "wg", "", "", 0).unwrap();
    db.extend(w.id, 0, 5.0).unwrap();
    let x = db.user(w.id).unwrap();
    assert_eq!((x.limit_gb, x.expires_at), (15.0, w.expires_at));
    // huge numbers do not overflow into the past
    db.extend(w.id, i64::MAX, f64::INFINITY).unwrap();
    let x = db.user(w.id).unwrap();
    assert!(x.expires_at > now() && x.limit_gb == 15.0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Until 4.2 a new account got the number of one that was deleted a second ago, and with it everything the running
/// program and the servers still knew by that number
#[test]
fn the_number_of_a_deleted_user_rests_for_a_while() {
    let (dir, db) = temp_db();
    let new = |n: &str| db.create_user(n, 1.0, 30, 1, "wg", "", "", 0).unwrap().id;
    let (a, b) = (new("a"), new("b"));
    db.delete_user(a).unwrap();
    assert!(new("c") > b);
    db.set("freed_numbers", &format!("{{\"{}\":{}}}", a, now() - 601));
    assert_eq!(new("d"), a);
    // a setting that does not read holds nothing back
    db.delete_user(a).unwrap();
    db.set("freed_numbers", "?");
    assert_eq!(new("e"), a);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deleting_a_user_keeps_open_orders() {
    let (dir, db) = temp_db();
    let u = db.create_user("a", 1.0, 30, 1, "wg", "", "", 0).unwrap();
    for st in ["pending", "waiting", "error", "done", "rejected"] {
        db.exec("INSERT INTO orders(tg_id,plan_id,kind,target,status,created) VALUES(1,1,'renew',?1,?2,0)", &[&u.id, &st]).unwrap();
    }
    db.delete_user(u.id).unwrap();
    let left: Vec<(String, i64)> = db.with(|c| {
        let mut s = c
            .prepare("SELECT status, target FROM orders ORDER BY id")
            .unwrap();
        let v: Vec<(String, i64)> = s
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .flatten()
            .collect();
        v
    });
    let want: Vec<(String, i64)> = ["pending", "waiting", "error", "done"]
        .iter()
        .map(|s| (s.to_string(), 0))
        .collect();
    assert_eq!(left, want);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_deleted_user_leaves_nothing_the_next_holder_of_its_number_could_use() {
    let (dir, db) = temp_db();
    let u = db.create_user("a", 1.0, 30, 1, "wg", "", "", 7).unwrap();
    for sql in [
        "INSERT INTO tg_tickets(token,tg_id,uid,p,exp) VALUES('t1',7,?1,'a',0)",
        "INSERT INTO devices(user_id,id,first_seen,last_seen) VALUES(?1,'dev',0,0)",
    ] {
        db.exec(sql, &[&u.id]).unwrap();
    }
    let left =
        || db.count("SELECT COUNT(*) FROM tg_tickets") + db.count("SELECT COUNT(*) FROM devices");
    db.set("drain_keep:n1", &format!("[{},99]", u.id));
    // a failure half way (the last table refuses the change): nothing at all is changed
    db.exec("CREATE TRIGGER no_tickets BEFORE DELETE ON tg_tickets BEGIN SELECT RAISE(ABORT, 'refused'); END", &[]).unwrap();
    assert!(db.delete_user(u.id).is_err());
    assert!(db.user(u.id).is_some());
    assert_eq!(left(), 2);
    assert_eq!(db.get("drain_keep:n1"), format!("[{},99]", u.id));
    db.exec("DROP TRIGGER no_tickets", &[]).unwrap();
    // then all of it at once
    db.delete_user(u.id).unwrap();
    assert!(db.user(u.id).is_none());
    assert_eq!(left(), 0);
    assert_eq!(db.get("drain_keep:n1"), "[99]");
    // (its rest is over)
    db.set("freed_numbers", "");
    let again = db.create_user("b", 1.0, 30, 1, "wg", "", "", 0).unwrap();
    assert_eq!(again.id, u.id);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A database of 4.3 with sales of the app, a campaign, claims and the settings of what is gone: the money stays in
/// the books, the rest goes, and the next start changes nothing more
#[test]
fn what_is_gone_leaves_only_its_orders() {
    let (dir, db) = temp_db();
    for sql in [
            "ALTER TABLE orders ADD COLUMN discount TEXT DEFAULT ''",
            "CREATE TABLE app_orders(id INTEGER PRIMARY KEY, public_id TEXT, plan_id INTEGER, target INTEGER, discount TEXT, toman INTEGER, ton_nano TEXT, memo TEXT, wallet TEXT, status TEXT, tx_hash TEXT, created INTEGER, paid_at INTEGER, user_id INTEGER)",
            "INSERT INTO app_orders VALUES(1,'a',5,0,'',90000,'2500','KANKI-1','w','paid','ff',1000,1001,12)",
            "INSERT INTO app_orders VALUES(2,'b',5,0,'',90000,'2500','KANKI-2','w','pending',NULL,1000,0,0)",
            "CREATE TABLE campaigns(id INTEGER PRIMARY KEY)",
            "CREATE TABLE claims(id TEXT PRIMARY KEY)",
            "INSERT INTO orders(tg_id,plan_id,kind,method,amount,status,ref,created,discount) VALUES(7,1,'new','card','1','done','',1,'OLD20')",
        ] {
            db.exec(sql, &[]).unwrap();
        }
    for k in [
        "np_key",
        "ai_key",
        "ch_id",
        "app_msg_until",
        "giveaway_secret",
        "bot_ux_v13",
    ] {
        db.set(k, "x");
    }
    db.set("channel", "@kept");
    for _ in 0..2 {
        db.with(super::migrate_lean).unwrap();
        assert_eq!(db.count("SELECT COUNT(*) FROM orders"), 2);
        assert_eq!(db.count("SELECT COUNT(*) FROM orders WHERE method='ton' AND status='done' AND target=12 AND ref='KANKI-1 2500 ff'"), 1);
        assert_eq!(
            db.count("SELECT COUNT(*) FROM orders WHERE deal='code:OLD20'"),
            1
        );
        assert_eq!(db.count("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('app_orders','campaigns','claims')"), 0);
    }
    for k in [
        "np_key",
        "ai_key",
        "ch_id",
        "app_msg_until",
        "giveaway_secret",
        "bot_ux_v13",
    ] {
        assert_eq!(
            db.count(&format!("SELECT COUNT(*) FROM settings WHERE k='{}'", k)),
            0,
            "{}",
            k
        );
    }
    assert_eq!(db.get("channel"), "@kept");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_panic_inside_a_transaction_rolls_it_back() {
    let (dir, db) = temp_db();
    let u = db.create_user("a", 1.0, 30, 1, "wg", "", "", 0).unwrap();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        db.immediate(|c| -> Result<(), String> {
            c.execute("UPDATE users SET limit_gb=99 WHERE id=?1", [u.id])
                .map_err(|e| e.to_string())?;
            panic!("in the middle of a change");
        })
    }));
    assert!(r.is_err());
    // the half change is gone and the next transaction opens normally
    assert_eq!(db.user(u.id).unwrap().limit_gb, 1.0);
    db.immediate(|c| {
        c.execute("UPDATE users SET limit_gb=2 WHERE id=?1", [u.id])
            .map_err(|e| e.to_string())
    })
    .unwrap();
    assert_eq!(db.user(u.id).unwrap().limit_gb, 2.0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn extensions_at_once_all_count_and_bad_numbers_are_clamped() {
    let (dir, db) = temp_db();
    let db = std::sync::Arc::new(db);
    let u = db.create_user("a", 10.0, 0, 1, "wg", "", "", 0).unwrap();
    let hs: Vec<_> = (0..16)
        .map(|_| {
            let db = db.clone();
            std::thread::spawn(move || db.extend(u.id, 0, 1.0).unwrap())
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    assert_eq!(db.user(u.id).unwrap().limit_gb, 26.0);
    assert!(db.extend(9999, 1, 1.0).is_err());
    let w = db
        .create_user("w", f64::NAN, 30, -5, "wg", "", "", 0)
        .unwrap();
    assert_eq!((w.limit_gb, w.max_conn), (0.0, 0));
    let h = db.create_user("h", 1e12, 30, 1, "wg", "", "", 0).unwrap();
    assert_eq!(h.limit_gb, 1_000_000.0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_tier_migration_is_marked_done_and_lookups_are_indexed() {
    let (dir, db) = temp_db();
    let u = db.create_user("a", 1.0, 30, 1, "xray", "", "", 5).unwrap();
    // the first open sets the tiers and marks it done; an account the admin made vip stays vip on a restart
    assert_eq!(db.get("mig_364_access"), "1");
    db.exec("UPDATE users SET tier='vip' WHERE id=?1", &[&u.id])
        .unwrap();
    drop(db);
    let db = Db::open(dir.join("kanki.db").to_str().unwrap());
    assert_eq!(db.user(u.id).unwrap().tier_raw, "vip");
    assert_eq!(db.users_of_tg(5).len(), 1);
    assert!(db.users_of_tg(6).is_empty());
    for ix in [
        "users_code",
        "users_tg",
        "orders_tg_target_status",
        "orders_target_status",
    ] {
        assert_eq!(
            db.count(&format!(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='{}'",
                ix
            )),
            1,
            "{}",
            ix
        );
    }
    assert!(Db::try_open(dir.join("no/such/dir/kanki.db").to_str().unwrap()).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn logs_are_trimmed_while_running() {
    let (dir, db) = temp_db();
    db.with(|c| {
            for _ in 0..(AUDIT_KEEP + 10) {
                c.execute("INSERT INTO audit(ts,actor,method,path,status,ip) VALUES(0,'a','POST','/x',200,'')", []).unwrap();
            }
        });
    // the trim runs on every 200th row (the counter is shared with other tests running at once)
    for _ in 0..100_000 {
        db.note_log_row();
        if db.count("SELECT COUNT(*) FROM audit") == AUDIT_KEEP {
            break;
        }
    }
    assert_eq!(db.count("SELECT COUNT(*) FROM audit"), AUDIT_KEEP);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 3.85: the retired cores (microtun, KPING, the removed gaming core) go from every account, every protocol list
/// and every setting; an account left with none gets its tier's list; it runs once and survives a reopen
#[test]
fn retired_cores_are_gone_from_accounts_and_settings() {
    let dir = std::env::temp_dir().join(format!("kanki-db-test-{}", crate::util::rand_token(8)));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("kanki.db");
    let only;
    {
        let db = Db::open(path.to_str().unwrap());
        db.create_user("a", 1.0, 30, 1, "wg,mtun", "", "", 0)
            .unwrap();
        db.create_user("b", 1.0, 30, 1, "xray,kmix,kping,awg", "", "", 0)
            .unwrap();
        db.create_user("c", 1.0, 30, 1, "xray,dns", "", "", 0)
            .unwrap();
        only = db.create_user("d", 1.0, 30, 1, "kmix", "", "", 0).unwrap();
        db.exec("UPDATE users SET tier='pro' WHERE id=?1", &[&only.id])
            .unwrap();
        db.exec("UPDATE users SET tier='pro' WHERE username='c'", &[])
            .unwrap();
        db.set("default_protocols", "wg,awg,hy2,kmix,mtun");
        db.set("vip_protocols", "kmix,dns");
        for k in [
            "kping_cfg",
            "mtun_cfg",
            "kmix_port",
            "kmix_secret",
            "kmix_nodes",
            "kmix_on",
            "dns_cfg",
            "dns_prev_s1",
            "allow_plain_http_kdns",
            "vip_tunnels",
        ] {
            db.set(k, "x");
        }
        // the WireGuard clients' resolvers are not Kanki DNS: they stay
        db.set("dns", "9.9.9.9");
        db.set("mig_400_cores", "");
    }
    let db = Db::open(path.to_str().unwrap());
    let mut protos: Vec<(String, String)> = db
        .users()
        .iter()
        .map(|u| (u.username.clone(), u.protocols.clone()))
        .collect();
    protos.sort();
    assert_eq!(
        protos,
        vec![
            ("a".into(), "wg".into()),
            ("b".into(), "xray,awg".into()),
            ("c".into(), "xray".into()),
            ("d".into(), "awg,wg".into())
        ]
    );
    assert_eq!(
        (db.get("default_protocols"), db.get("vip_protocols")),
        ("wg,awg,hy2".into(), "".into())
    );
    assert_eq!(db.get("dns"), "9.9.9.9");
    // the stored tier survives a restart: a list of only the old gaming core lifts nobody to VIP, and a PRO
    // account whose list is only Xray is not cut back to basic
    let tiers: Vec<(String, String)> = db
        .users()
        .iter()
        .filter(|u| u.username == "c" || u.username == "d")
        .map(|u| (u.username.clone(), u.tier_raw.clone()))
        .collect();
    assert_eq!(tiers.len(), 2);
    assert!(tiers.iter().all(|(_, t)| t == "pro"), "{:?}", tiers);
    for k in [
        "kping_cfg",
        "mtun_cfg",
        "kmix_port",
        "kmix_secret",
        "kmix_nodes",
        "kmix_on",
        "dns_cfg",
        "dns_prev_s1",
        "allow_plain_http_kdns",
        "vip_tunnels",
    ] {
        assert_eq!(
            db.count(&format!("SELECT COUNT(*) FROM settings WHERE k='{}'", k)),
            0,
            "{}",
            k
        );
    }
    assert_eq!(db.get("mig_400_cores"), "1");
    // a second open finds nothing to do and changes nothing
    db.set("default_protocols", "wg,kmix");
    drop(db);
    let db = Db::open(path.to_str().unwrap());
    assert_eq!(db.get("default_protocols"), "wg,kmix");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mixplus_is_cleaned_out() {
    let dir = std::env::temp_dir().join(format!("kanki-db-test-{}", crate::util::rand_token(8)));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("kanki.db");
    {
        let db = Db::open(path.to_str().unwrap());
        db.create_user("a", 1.0, 30, 1, "wg,kgame,dns", "", "", 0)
            .unwrap();
        db.create_user("b", 1.0, 30, 1, "kgame", "", "", 0).unwrap();
        db.create_user("c", 1.0, 30, 1, "awg,khq", "", "", 0)
            .unwrap();
        db.set("default_protocols", "wg,awg,kgame");
        db.set("kgame_cfg", "{}");
        db.set("kc_door", "x");
    }
    // the cleanup runs when the database is opened again (on the next start)
    let db = Db::open(path.to_str().unwrap());
    let mut protos: Vec<(String, String)> = db
        .users()
        .iter()
        .map(|u| (u.username.clone(), u.protocols.clone()))
        .collect();
    protos.sort();
    assert_eq!(
        protos,
        vec![
            ("a".into(), "wg,dns".into()),
            ("b".into(), "".into()),
            ("c".into(), "awg".into())
        ]
    );
    assert_eq!(db.get("default_protocols"), "wg,awg");
    assert_eq!(db.get("kgame_cfg"), "");
    assert_eq!(db.get("kc_door"), "");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 4.5.2: a database 4.5.1 wrote gets the catalog's plan label back once; a label of the owner's own stays, and a
/// database 4.5.1 never opened is not touched
#[test]
fn the_plan_label_of_4_5_1_is_taken_back_once() {
    let (dir, db) = temp_db();
    let path = dir.join("kanki.db");
    let path = path.to_str().unwrap();
    let label = |db: &Db, name: &str| -> String {
        db.with(|c| {
            c.query_row("SELECT badge FROM plans WHERE name=?1", [name], |r| {
                r.get(0)
            })
        })
        .unwrap()
    };
    db.exec("INSERT INTO plans(name,days,gb,toman,service,badge) VALUES('l1',90,200,1000,'basic','⭐ به‌صرفه‌ترین'),('l2',30,50,900,'basic','🔥 داغ')", &[]).unwrap();
    drop(db);
    let db = Db::open(path);
    assert_eq!(label(&db, "l1"), "⭐ به‌صرفه‌ترین", "no mark, no change");
    db.set("plan_labels_v2", "1");
    drop(db);
    let db = Db::open(path);
    assert_eq!(label(&db, "l1"), crate::shop::BADGE_BEST);
    assert_eq!(label(&db, "l2"), "🔥 داغ");
    assert_eq!(db.get("plan_labels_v2"), "", "the mark is gone");
    db.exec(
        "UPDATE plans SET badge='⭐ به‌صرفه‌ترین' WHERE name='l2'",
        &[],
    )
    .unwrap();
    drop(db);
    assert_eq!(label(&Db::open(path), "l2"), "⭐ به‌صرفه‌ترین", "only once");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A server's peers for a round: as `peer` has them, without their private keys
#[test]
fn the_peers_of_a_server_are_read_without_their_private_keys() {
    crate::secrets::init_for_tests();
    let app = crate::test_app();
    let db = &app.db;
    for (uid, node, proto) in [
        (1, "a", "wg"),
        (1, "a", "awg"),
        (2, "a", "wg"),
        (1, "b", "wg"),
        (3, "a", "wg"),
    ] {
        db.ensure_peer(uid, node, proto).unwrap();
    }
    db.exec(
        "UPDATE peers SET rx=user_id*10, tx=user_id*7 WHERE proto='wg'",
        &[],
    )
    .unwrap();
    let one = |uid: i64, proto: &str| {
        (
            (uid, proto.to_string()),
            SyncPeer::from(db.peer(uid, "a", proto).unwrap()),
        )
    };
    let want = NodePeers::from([one(1, "wg"), one(1, "awg"), one(2, "wg"), one(3, "wg")]);
    assert_eq!(
        (want[&(2, "wg".into())].rx, want[&(2, "wg".into())].tx),
        (20, 14)
    );
    assert!(want.values().all(|p| p.psk.len() == 44), "opened");
    assert_eq!(db.node_peers("a"), want);
    // private keys that are not even text: `peer` cannot read them, a round does not ask for them
    db.exec("UPDATE peers SET privkey=X'00ff'", &[]).unwrap();
    assert!(db.peer(1, "a", "wg").is_none());
    assert_eq!(db.node_peers("a"), want);
    // one that cannot be read costs the others nothing
    db.exec(
        "UPDATE peers SET ip=NULL WHERE user_id=2 AND node_id='a'",
        &[],
    )
    .unwrap();
    let left = db.node_peers("a");
    assert_eq!(left.len(), 3);
    assert!(!left.contains_key(&(2, "wg".to_string())));
    assert!(db.node_peers("nobody").is_empty());
}

/// Written ahead, and to the disk with the checkpoints
#[test]
fn the_database_syncs_as_wal_needs_it() {
    let app = crate::test_app();
    let mode: String = app
        .db
        .with(|c| c.query_row("PRAGMA journal_mode", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(
        (mode.as_str(), app.db.count("PRAGMA synchronous")),
        ("wal", 1)
    );
}
