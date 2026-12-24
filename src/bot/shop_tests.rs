//! Tests of `shop`
/// 3.85: a part that is given but wrong is refused (never quietly the default); 20 volume tiers at most
#[test]
fn a_wrong_price_list_part_is_refused() {
    use serde_json::json;
    assert!(super::parse(&json!({"margin": 20})).is_ok());
    for bad in [
        json!({"margin": "abc"}),
        json!({"tiers": "x"}),
        json!({"tiers": []}),
        json!({"gb": 5}),
        json!({"days": [1, "x"]}),
        json!({"services": {"vip": {"base": "lots"}}}),
        json!({"users": true}),
        json!("nope"),
    ] {
        assert!(super::parse(&bad).is_err(), "{}", bad);
    }
    let many: Vec<_> = (1..=21).map(|i| json!([i * 10, 1000])).collect();
    assert!(super::parse(&json!({"tiers": many})).is_err());
}

use super::*;

/// The default price list with the curated catalog as its floor (as `pricing(db)` gives after the migration)
fn with_curated() -> Pricing {
    Pricing {
        floors: CURATED
            .iter()
            .map(|(svc, gb, days, users, toman, _)| Floor {
                svc: svc.to_string(),
                gb: *gb,
                days: *days,
                users: *users,
                toman: *toman,
            })
            .collect(),
        ..Default::default()
    }
}

const DAYS: [i64; 8] = [15, 30, 45, 60, 75, 90, 120, 180];

#[test]
fn the_formula_scales_users_with_time_and_never_prices_a_short_plan_as_a_fraction() {
    let p = Pricing::default();
    assert_eq!(
        (months(15), months(20), months(30)),
        (0.65, 20.0 / 30.0, 1.0)
    );
    assert!((months(60) - 1.85).abs() < 1e-9 && (months(180) - (1.0 + 0.85 * 5.0)).abs() < 1e-9);
    // 15 days: the time part is 65 % of a month, never a negative month
    let v = &p.basic;
    assert!(
        (p.raw("basic", 20.0, 15, 1) - (v.base * 0.65 + v.factor * p.volume(20.0))).abs() < 1e-6
    );
    // an extra user costs a month's fee for every month of the plan (the later ones at 85 %)
    for d in DAYS {
        for u in 1..4 {
            let extra = p.raw("vip", 50.0, d, u + 1) - p.raw("vip", 50.0, d, u);
            assert!(
                (extra - p.vip.user * months(d)).abs() < 1e-6,
                "{} days {} users",
                d,
                u
            );
        }
    }
    // 180 days for 4 users: the users alone are more than 5 months of three extra users at the base fee
    let users_part = p.raw("pro", 100.0, 180, 4) - p.raw("pro", 100.0, 180, 1);
    assert!(users_part >= 3.0 * p.pro.user * 5.0, "{}", users_part);
    // the same numbers the mini app shows (its copy of the formula is checked against these in the audit)
    for (s, gb, d, u, t) in [
        ("basic", 10.0, 15, 1, 40000),
        ("vip", 120.0, 90, 3, 470000),
        ("pro", 75.0, 45, 2, 195000),
        ("basic", 255.0, 105, 4, 610000),
        ("pro", 300.0, 180, 4, 905000),
    ] {
        assert_eq!(
            p.price(s, gb, d, u, true),
            t,
            "{} {} GB {} days {} users",
            s,
            gb,
            d,
            u
        );
    }
}

#[test]
fn custom_prices_never_fall_with_a_bigger_choice_and_meet_the_listed_plans() {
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
                    assert!(
                        t >= last,
                        "{} {} GB {} d {} u: {} < {}",
                        svc,
                        gb,
                        d,
                        u,
                        t,
                        last
                    );
                    last = t;
                    // never cheaper for more days or more users
                    if let Some(nd) = DAYS.iter().find(|x| **x > d) {
                        assert!(
                            p.price(svc, gb, *nd, u, true) >= t
                                && bare.price(svc, gb, *nd, u, true)
                                    > bare.price(svc, gb, d, u, true),
                            "{} {} GB {}→{} d {} u",
                            svc,
                            gb,
                            d,
                            nd,
                            u
                        );
                    }
                    if u < 4 {
                        assert!(
                            p.price(svc, gb, d, u + 1, true) >= t
                                && bare.price(svc, gb, d, u + 1, true)
                                    > bare.price(svc, gb, d, u, true),
                            "{} {} GB {} d {}→{} u",
                            svc,
                            gb,
                            d,
                            u,
                            u + 1
                        );
                    }
                    // the formula alone (no floor) rises with every 10 GB
                    if gb + 10.0 <= 300.0 {
                        assert!(
                            bare.price(svc, gb + 10.0, d, u, true)
                                > bare.price(svc, gb, d, u, true),
                            "{} {} GB",
                            svc,
                            gb
                        );
                    }
                    // never over a listed plan of the service that gives as much or more, whatever its own formula says
                    let cap = p.cap(svc, gb, d, u);
                    assert!(
                        cap.is_none_or(|c| t <= c),
                        "{} {} GB {} d {} u: {} over {:?}",
                        svc,
                        gb,
                        d,
                        u,
                        t,
                        cap
                    );
                    // at least 15 % over every listed plan of the service that it covers, unless such a plan stops it
                    for f in p
                        .floors
                        .iter()
                        .filter(|f| f.svc == *svc && f.gb <= gb && f.days <= d && f.users <= u)
                    {
                        assert!(
                            t as f64 >= f.toman as f64 * 1.15 || Some(t) == cap,
                            "{} {} GB {} d {} u: {} vs listed {}",
                            svc,
                            gb,
                            d,
                            u,
                            t,
                            f.toman
                        );
                    }
                    // a 15-day plan is its own price: under the 30-day one, over 65 % of the time part
                    if d == 15 {
                        assert!(
                            t <= p.price(svc, gb, 30, u, true),
                            "{} {} GB {} u",
                            svc,
                            gb,
                            u
                        );
                    }
                }
            }
        }
    }
    // the exact size of a listed plan costs what the bot's list says, in every service (VIP 50 GB · 30 days · 1 user: 190,000)
    for (svc, gb, days, users, toman, _) in CURATED.iter().copied() {
        assert_eq!(p.price(svc, gb, days, users, true), toman);
    }
    // a little less of a listed plan costs no more than it; a little more is a custom plan's own rate again
    assert_eq!(p.price("pro", 75.0, 30, 2, true), 200000);
    assert_eq!(p.price("vip", 55.0, 30, 1, true), 235000);
    // a listed plan of another tier is never a floor: the tiers stay apart in price
    assert!(p.price("basic", 100.0, 30, 3, true) < p.price("pro", 100.0, 30, 3, true));
    assert!(p.price("pro", 100.0, 30, 3, true) < p.price("vip", 100.0, 30, 3, true));
    // a floor without a matching size (more users than the listed plan) still applies to the bigger plan
    assert!(p.price("vip", 100.0, 30, 3, true) as f64 >= 270000.0 * 1.15);
}

/// The owner's two rules: how far a custom plan stays above the listed ones, and «even», which holds the sizes under the
/// smallest listed plan against it too. In every setting a listed size costs the listed price and more never costs less
#[test]
fn the_owner_sets_how_custom_plans_stand_to_the_listed_ones() {
    let list = |floor_pct: f64, even: bool| Pricing {
        floor_pct,
        even,
        ..with_curated()
    };
    // without it 5 GB less than the listed 50 GB plan (190,000) was a way around it
    let (off, on) = (list(FLOOR_PCT, false), list(FLOOR_PCT, true));
    assert_eq!(off.price("vip", 45.0, 30, 1, true), 130000);
    // the same numbers the mini app's copy of the formula is held to (scripts/miniapp-audit.js)
    for (svc, gb, days, users, toman) in [
        ("vip", 45.0, 30, 1, 190000),
        ("vip", 20.0, 30, 1, 160000),
        ("pro", 30.0, 30, 2, 185000),
        ("basic", 10.0, 15, 1, 55000),
        ("vip", 300.0, 180, 4, 1790000),
    ] {
        assert_eq!(
            on.price(svc, gb, days, users, true),
            toman,
            "{} {}",
            svc,
            gb
        );
    }
    let near = list(0.0, true);
    assert_eq!(near.price("vip", 45.0, 30, 1, true), 185000);
    assert_eq!(near.price("vip", 55.0, 30, 1, true), 205000);
    for p in [off, on, near, list(100.0, true), list(0.0, false)] {
        for (svc, gb, days, users, toman, _) in CURATED.iter().copied() {
            assert_eq!(p.price(svc, gb, days, users, true), toman);
        }
        for svc in SERVICES {
            let mut last = 0;
            for gb in (2..=60).map(|x| (x * 5) as f64) {
                let t = p.price(svc, gb, 30, 1, true);
                assert!(t >= last, "{} {} GB: {} after {}", svc, gb, t, last);
                assert!(p.price(svc, gb, 45, 1, true) >= t && p.price(svc, gb, 30, 2, true) >= t);
                last = t;
            }
        }
    }
    // what is saved is read back, and nothing but a switch is one
    let kept = parse(&list(5.0, true).to_json()).unwrap();
    assert_eq!((kept.floor_pct, kept.even), (5.0, true));
    assert!(
        parse(&json!({ "floor_pct": 101 })).is_err() && parse(&json!({ "even": "1" })).is_err()
    );
    // the owner's examples keep to the sizes on offer, also a list that begins after a month or has one size
    assert_eq!(list(15.0, false).samples("vip").0, 30);
    let one = Pricing {
        min_gb: 60,
        max_gb: 60,
        min_days: 60,
        max_days: 60,
        ..with_curated()
    };
    let t = one.price("vip", 60.0, 60, 1, true);
    assert_eq!(one.samples("vip"), (60, vec![(60, t)]));
}

#[test]
fn the_kept_price_list_follows_every_change_at_once() {
    let d = db();
    assert!(curated_once(&d));
    let before = pricing(&d);
    assert_eq!(before.floors.len(), 12);
    // the admin raises a listed plan: the floor (and the custom price) follows on the very next read
    d.exec(
        "UPDATE plans SET toman=400000 WHERE active=1 AND service='vip' AND gb=50 AND conns=1",
        &[],
    )
    .unwrap();
    let now = pricing(&d);
    assert_eq!(now.floor("vip", 50.0, 30, 1), 400000.0);
    assert_eq!(now.price("vip", 60.0, 30, 3, true), 680000);
    d.set("pricing", &json!({"margin": 30}).to_string());
    assert_eq!(pricing(&d).margin, 30.0);
    // a retired plan is no floor
    d.exec(
        "UPDATE plans SET active=0 WHERE service='vip' AND gb=50 AND conns=1",
        &[],
    )
    .unwrap();
    assert!(pricing(&d).price("vip", 60.0, 30, 3, true) < 680000);
}

#[test]
fn a_price_list_is_read_with_its_defaults_and_checked() {
    let p = parse(&json!({ "services": { "vip": { "base": "60000" } }, "margin": 5 })).unwrap();
    assert!(Pricing::default().to_json()["floors"]
        .as_array()
        .is_some_and(|a| a.is_empty()));
    assert_eq!((p.vip.base, p.vip.user, p.margin), (60000.0, 25000.0, 5.0));
    assert!(parse(&json!({ "margin": 500 })).is_err());
    assert!(parse(&json!({ "tiers": [[50, 1000], [20, 900]] })).is_err());
    assert!(parse(&json!({ "tiers": [[0, 1000], [20, 900]] })).is_err());
    // a list without an open end keeps its last rate for the rest
    let p = parse(&json!({ "tiers": [[20, 1000]] })).unwrap();
    assert_eq!(p.tiers, vec![(20.0, 1000.0), (0.0, 1000.0)]);
    assert_eq!(parse(&p.to_json()).unwrap(), p);
    assert_eq!(
        parse(&Pricing::default().to_json()).unwrap(),
        Pricing::default()
    );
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
    // 3.78: a custom plan is of the tier asked for; the names before 3.78 read as their tier, an unknown one is vip
    let pro = custom_plan(&d, "pro", 25, 30, 1).unwrap();
    assert_eq!(custom_plan(&d, "game", 25, 30, 1).unwrap(), pro);
    let basic = custom_plan(&d, "basic", 25, 30, 1).unwrap();
    assert_eq!(custom_plan(&d, "v2ray", 25, 30, 1).unwrap(), basic);
    assert_eq!(custom_plan(&d, "gold';--", 25, 30, 1).unwrap(), a);
    let svc_of = |id: i64| {
        d.with(|c| {
            c.query_row("SELECT service FROM plans WHERE id=?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
        })
    };
    assert_eq!(
        (svc_of(basic).as_str(), svc_of(pro).as_str()),
        ("basic", "pro")
    );
    let price_of = |id: i64| {
        d.with(|c| {
            c.query_row("SELECT toman FROM plans WHERE id=?1", [id], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
        })
    };
    assert!(price_of(basic) < price_of(pro) && price_of(pro) < price_of(a));
    let (toman, active, svc): (i64, i64, String) = d.with(|c| {
        c.query_row(
            "SELECT toman,active,service FROM plans WHERE id=?1",
            [a],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    });
    assert_eq!(
        (toman, active, svc.as_str()),
        (pricing(&d).price("vip", 25.0, 30, 1, true), 2, "vip")
    );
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
    d.exec(
        "INSERT INTO plans(name,days,gb,toman,active) VALUES('old',30,10,1000,1)",
        &[],
    )
    .unwrap();
    d.exec(
        "INSERT INTO plans(name,days,gb,toman,active) VALUES('sold',30,10,2000,1)",
        &[],
    )
    .unwrap();
    d.exec(
        "INSERT INTO plans(name,days,gb,toman,active) VALUES('retired',30,10,3000,0)",
        &[],
    )
    .unwrap();
    let sold: i64 = d.with(|c| {
        c.query_row("SELECT id FROM plans WHERE name='sold'", [], |r| r.get(0))
            .unwrap()
    });
    d.exec(
        "INSERT INTO orders(tg_id,plan_id,kind,status,created) VALUES(1,?1,'new','done',0)",
        &[&sold],
    )
    .unwrap();
    let custom = custom_plan(&d, "vip", 25, 30, 1).unwrap();
    assert!(curated_once(&d));
    let on: Vec<(String, f64, i64, i64, String)> = d.with(|c| {
        let mut s = c
            .prepare("SELECT service,gb,conns,toman,badge FROM plans WHERE active=1 ORDER BY id")
            .unwrap();
        let v = s
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap()
            .filter_map(|x| x.ok())
            .collect();
        v
    });
    // 3.78: twelve plans, four a tier, at the owner's prices
    assert_eq!(on.len(), 12);
    for t in ["basic", "pro", "vip"] {
        assert_eq!(on.iter().filter(|x| x.0 == t).count(), 4, "{}: {:?}", t, on);
    }
    assert!(on.contains(&("basic".into(), 30.0, 1, 90000, String::new())));
    assert!(on.contains(&("basic".into(), 200.0, 3, 370000, BADGE_BEST.into())));
    assert!(on.contains(&("pro".into(), 80.0, 2, 200000, BADGE_OFFER.into())));
    assert!(on.contains(&("pro".into(), 250.0, 3, 520000, BADGE_BEST.into())));
    assert!(on.contains(&("vip".into(), 50.0, 1, 190000, String::new())));
    assert!(on.contains(&("vip".into(), 300.0, 3, 680000, BADGE_BEST.into())));
    let days: Vec<i64> = d.with(|c| {
        let mut s = c
            .prepare("SELECT days FROM plans WHERE active=1 AND service='vip' ORDER BY toman")
            .unwrap();
        let v = s
            .query_map([], |r| r.get(0))
            .unwrap()
            .filter_map(|x| x.ok())
            .collect();
        v
    });
    assert_eq!(days, vec![30, 30, 60, 90]);
    // the replaced plans are gone, the sold one too; the custom purchase stays
    let left = |n: &str| {
        d.with(|c| {
            c.query_row("SELECT COUNT(*) FROM plans WHERE name=?1", [n], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
        })
    };
    assert_eq!((left("old"), left("retired"), left("sold")), (0, 0, 0));
    let cs: i64 = d.with(|c| {
        c.query_row("SELECT active FROM plans WHERE id=?1", [custom], |r| {
            r.get(0)
        })
        .unwrap()
    });
    assert_eq!(cs, 2);
    let name: String = d.with(|c| {
        c.query_row(
            &format!(
                "SELECT {} FROM orders o LEFT JOIN plans p ON p.id=o.plan_id",
                crate::plans::was("o", "name")
            ),
            [],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(name, "sold");
    // the admin's change after the migration is never overwritten
    d.exec(
        "UPDATE plans SET toman=77000 WHERE active=1 AND service='vip' AND gb=50",
        &[],
    )
    .unwrap();
    assert!(!curated_once(&d));
    let t: i64 = d.with(|c| {
        c.query_row(
            "SELECT toman FROM plans WHERE active=1 AND service='vip' AND gb=50",
            [],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(t, 77000);
}

#[test]
fn a_tier_multiplier_raises_only_that_tiers_custom_plans_and_old_keys_still_read() {
    let d = db();
    let before = pricing(&d);
    // a price list saved before 3.78 (the old service names) keeps its values under the new tiers
    d.set("pricing", &json!({"services": {"v2ray": {"base": 30000}, "game": {"base": 41000}, "pro": {"mult": 1.2}}}).to_string());
    let p = pricing(&d);
    assert_eq!(
        (p.basic.base, p.pro.base, p.pro.mult, p.vip.mult),
        (30000.0, 41000.0, 1.2, 1.0)
    );
    // only PRO's custom plans move, by the multiplier, and only custom ones (a listed price stays as it is)
    let bare = |svc: &str| {
        Pricing {
            floors: vec![],
            ..p.clone()
        }
        .price(svc, 50.0, 30, 1, true)
    };
    let unit = Pricing {
        pro: Svc {
            mult: 1.0,
            ..p.pro.clone()
        },
        floors: vec![],
        ..p.clone()
    };
    assert!(bare("pro") > unit.price("pro", 50.0, 30, 1, true));
    assert_eq!(
        bare("vip"),
        Pricing {
            floors: vec![],
            ..before.clone()
        }
        .price("vip", 50.0, 30, 1, true)
    );
    assert_eq!(
        p.price("pro", 50.0, 30, 1, false),
        unit.price("pro", 50.0, 30, 1, false)
    );
    // the JSON the mini app reads carries every tier with its multiplier, by the new names
    let j = p.to_json();
    assert_eq!(
        (
            j["services"]["pro"]["mult"].as_f64(),
            j["services"]["basic"]["base"].as_f64()
        ),
        (Some(1.2), Some(30000.0))
    );
    assert!(j["services"]["v2ray"].is_null() && j["services"]["game"].is_null());
    // out of range: refused
    assert!(parse(&json!({"services": {"vip": {"mult": 0.1}}})).is_err());
    assert!(parse(&json!({"services": {"vip": {"mult": 9}}})).is_err());
}

#[test]
fn a_failed_catalog_load_changes_nothing_and_stays_pending() {
    let d = db();
    d.exec(
        "INSERT INTO plans(name,days,gb,toman,active) VALUES('old',30,10,1000,1)",
        &[],
    )
    .unwrap();
    // a trigger that refuses new plans makes the load fail half-way: everything rolls back
    d.with(|c| c.execute_batch("CREATE TRIGGER no_new BEFORE INSERT ON plans WHEN NEW.toman=520000 BEGIN SELECT RAISE(ABORT,'refused'); END;")).unwrap();
    assert!(!curated_once(&d));
    let (n, old): (i64, i64) = d.with(|c| {
        c.query_row(
            "SELECT COUNT(*), SUM(name='old' AND active=1) FROM plans",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    });
    assert_eq!((n, old), (1, 1));
    assert_ne!(d.get(CURATED_FLAG), "1");
    d.with(|c| c.execute_batch("DROP TRIGGER no_new;")).unwrap();
    assert!(curated_once(&d));
}
