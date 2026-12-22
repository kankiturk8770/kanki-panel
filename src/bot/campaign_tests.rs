//! Campaigns and code rules: who gets what, how often, and what happens when two orders come at the same moment
use super::*;

fn at(s: &str) -> i64 {
    read_date(s).unwrap_or_else(|| panic!("date {s}"))
}

fn buy(tg: i64, kind: &'static str) -> Buy<'static> {
    Buy {
        tg,
        kind,
        service: "vip",
        toman: 100_000,
    }
}

/// A campaign that runs now, changed by `more`
fn camp(app: &App, more: Value) -> i64 {
    let t = now();
    let mut b = json!({ "title": "یلدا", "occasion": "yalda", "kind": "discount", "pct": 20, "applies": "all", "tiers": "", "per_user": 0, "max_uses": 0,
        "ends": write_date(t + 2 * DAY) });
    for (k, v) in more.as_object().unwrap() {
        b[k] = v.clone();
    }
    let k = read(&b, t).unwrap();
    app.db.with(|c| {
        c.execute("INSERT INTO campaigns(occasion,title,kind,pct,gb,days,applies,tiers,min_toman,per_user,max_uses,starts,ends,announce,note,created,state) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,'on')",
            params![k.occasion, k.title, k.kind, k.pct, k.gb, k.days, k.applies, k.tiers, k.min_toman, k.per_user, k.max_uses, k.starts, k.ends, k.announce, k.note, t]).unwrap();
        c.last_insert_rowid()
    })
}

fn deal(app: &App, b: &Buy, own: Own) -> Deal {
    app.db.with(|c| deal_of(c, b, &own, now())).unwrap()
}

fn order(app: &App, tg: i64, d: &Deal, status: &str) -> i64 {
    app.db.with(|c| {
        c.execute("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created,deal,bonus) VALUES(?1,1,'new',0,'card','1',?2,'',?3,?4,?5,?6)",
            params![tg, status, d.key.strip_prefix("code:").unwrap_or(""), now(), d.key, d.bonus]).unwrap();
        c.last_insert_rowid()
    })
}

#[test]
fn an_occasion_finds_its_own_days() {
    let of = |key: &str, t: i64| {
        let o = OCCASIONS.iter().find(|o| o.0 == key).unwrap();
        let (a, b) = window(&o.3, o.4, t);
        (write_date(a), write_date(b))
    };
    let autumn = at("1405/08/12 19:45");
    assert_eq!(write_date(autumn), "1405/08/12 19:45");
    assert_eq!(
        of("yalda", autumn),
        ("1405/09/30 00:00".into(), "1405/10/02 00:00".into())
    );
    // in the middle of it: from now to its end; after it: next year's
    assert_eq!(
        of("yalda", at("1405/10/01 09:30")),
        ("1405/10/01 09:30".into(), "1405/10/02 00:00".into())
    );
    assert_eq!(of("yalda", at("1405/10/02 00:01")).0, "1406/09/30 00:00");
    assert_eq!(of("nowruz", autumn).0, "1406/01/01 00:00");
    assert_eq!(of("chaharshanbe", autumn).0, "1405/12/25 00:00");
    // the moon's: Eid al-Fitr 1448 is about 10 March 2027
    assert_eq!(of("fetr", autumn).0, "1405/12/19 00:00");
    // 27 November 2026 and 25 December 2026
    assert_eq!(of("blackfriday", autumn).0, "1405/09/06 00:00");
    assert_eq!(of("newyear", autumn).0, "1405/10/04 00:00");
    // Persian digits are read, days that do not exist are not
    assert_eq!(read_date("۱۴۰۵/۱۰/۰۱"), Some(at("1405/10/01")));
    for bad in [
        "1405/13/01",
        "1405/12/31",
        "2026/12/21",
        "1405/10",
        "",
        "1405/10/01 25:00",
    ] {
        assert_eq!(read_date(bad), None, "{}", bad);
    }
}

#[test]
fn a_campaign_is_only_what_the_form_allows() {
    let t = now();
    let good = json!({ "title": "یلدا", "occasion": "yalda", "kind": "discount", "pct": "۲۰", "applies": "all", "ends": write_date(t + DAY) });
    let k = read(&good, t).unwrap();
    assert_eq!((k.pct, k.kind.as_str(), k.starts), (20, "discount", t));
    for (key, v) in [
        ("title", json!("")),
        ("title", json!("ا".repeat(61))),
        ("kind", json!("free")),
        ("pct", json!(0)),
        ("pct", json!(91)),
        ("pct", json!(-5)),
        ("applies", json!("buyers")),
        ("tiers", json!("vip,admin")),
        ("gb", json!(100_000)),
        ("days", json!(400)),
        ("ends", json!(write_date(t - DAY))),
        ("ends", json!(write_date(t + 100 * DAY))),
        ("ends", json!("soon")),
        ("announce", json!("everyone")),
        ("max_uses", json!("many")),
    ] {
        let mut b = good.clone();
        b[key] = v.clone();
        assert!(read(&b, t).is_err(), "{} {}", key, v);
    }
    // a gift and an extra need something to give; only a gift is for past buyers
    let mut g = good.clone();
    g["kind"] = json!("gift");
    g["applies"] = json!("buyers");
    assert!(read(&g, t).is_err());
    g["gb"] = json!(5);
    assert!(read(&g, t).is_ok());
}

#[test]
fn the_best_single_reduction_counts_and_never_two_together() {
    let app = crate::test_app();
    let none = Own::default();
    assert_eq!(deal(&app, &buy(1, "new"), none), Deal::default());
    let id = camp(&app, json!({}));
    let d = deal(&app, &buy(1, "new"), none);
    assert_eq!((d.pct, d.key.as_str()), (20, format!("camp:{id}").as_str()));
    // a code of the same size is not spent; a better one is taken alone, never 20 + 50
    let code = |pct| Own {
        code: "X",
        code_pct: pct,
        offer_pct: 0,
    };
    assert_eq!(
        deal(&app, &buy(1, "new"), code(20)).key,
        format!("camp:{id}")
    );
    let d = deal(&app, &buy(1, "new"), code(50));
    assert_eq!((d.pct, d.key.as_str()), (50, "code:X"));
    // the first-purchase offer: the same rule
    let offer = Own {
        offer_pct: 30,
        ..Default::default()
    };
    assert_eq!(deal(&app, &buy(1, "new"), offer).key, "offer");
    // the larger campaign wins; an upgrade gets none of them
    let big = camp(&app, json!({ "pct": 40, "applies": "renew" }));
    assert_eq!(
        deal(&app, &buy(1, "renew"), none).key,
        format!("camp:{big}")
    );
    assert_eq!(deal(&app, &buy(1, "new"), none).key, format!("camp:{id}"));
    assert_eq!(deal(&app, &buy(1, "upgrade"), offer), Deal::default());
}

#[test]
fn a_campaign_keeps_to_its_tier_its_price_and_its_time() {
    let app = crate::test_app();
    let id = camp(&app, json!({ "tiers": "basic,vip", "min_toman": 90_000 }));
    let key = format!("camp:{id}");
    let ok = |b: &Buy| deal(&app, b, Own::default()).key == key;
    assert!(ok(&buy(1, "new")));
    assert!(!ok(&Buy {
        service: "pro",
        ..buy(1, "new")
    }));
    assert!(!ok(&Buy {
        toman: 89_999,
        ..buy(1, "new")
    }));
    let set = |sql: &str| app.db.exec(sql, &[]).unwrap();
    set("UPDATE campaigns SET starts=starts+86400");
    assert!(!ok(&buy(1, "new")), "its time has not come");
    set("UPDATE campaigns SET starts=starts-3*86400, ends=starts-86400");
    assert!(!ok(&buy(1, "new")), "it is over");
    set("UPDATE campaigns SET ends=ends+9*86400, state='stopped'");
    assert!(!ok(&buy(1, "new")), "the admin stopped it");
}

/// One person cannot take a campaign, a code or the first-purchase offer twice by starting two orders side by side,
/// and the last use goes to one order only
#[test]
fn two_orders_at_once_share_one_use() {
    let app = crate::test_app();
    let t = now();
    let id = camp(&app, json!({ "per_user": 1, "max_uses": 2 }));
    let b = buy(1, "new");
    let d = deal(&app, &b, Own::default());
    assert_eq!(d.key, format!("camp:{id}"));
    let open = |d: &Deal, b: &Buy| app.db.with(|c| still_open(c, d, b, t)).unwrap();
    assert!(open(&d, &b));
    order(&app, 1, &d, "waiting");
    // the second order was priced before the first was written: refused when it is written
    assert!(!open(&d, &b));
    assert_eq!(deal(&app, &b, Own::default()).key, "");
    // somebody else still can, and that was the last of two
    let b2 = buy(2, "new");
    assert!(open(&d, &b2));
    order(&app, 2, &d, "pending");
    assert!(!open(&d, &buy(3, "new")));
    // an order that was never paid gives its use back after a day
    app.db
        .exec(
            "UPDATE orders SET created=created-90000 WHERE status='waiting'",
            &[],
        )
        .unwrap();
    assert!(open(&d, &buy(3, "new")));
    // the first-purchase offer
    let offer = Own {
        offer_pct: 50,
        ..Default::default()
    };
    let o = deal(&app, &buy(9, "new"), offer);
    assert_eq!(o.key, "offer");
    order(&app, 9, &o, "waiting");
    assert!(!open(&o, &buy(9, "new")));
    assert_ne!(deal(&app, &buy(9, "new"), offer).key, "offer");
}

#[test]
fn a_code_keeps_to_its_own_rules() {
    let app = crate::test_app();
    app.db.exec("INSERT INTO discounts(code,percent,uses_left,per_user,min_toman,applies,tiers) VALUES('ONCE',20,100,1,50000,'new','vip')", &[]).unwrap();
    app.db
        .exec(
            "INSERT INTO discounts(code,percent,uses_left) VALUES('OLD',20,100)",
            &[],
        )
        .unwrap();
    let why = |code: &str, b: &Buy| app.db.with(|c| code_rule(c, code, b, now())).unwrap();
    assert_eq!(why("ONCE", &buy(1, "new")), None);
    assert!(why("ONCE", &buy(1, "renew")).unwrap().contains("خرید جدید"));
    assert!(why(
        "ONCE",
        &Buy {
            service: "pro",
            ..buy(1, "new")
        }
    )
    .is_some());
    assert!(why(
        "ONCE",
        &Buy {
            toman: 49_999,
            ..buy(1, "new")
        }
    )
    .unwrap()
    .contains("50,000"));
    let d = Deal {
        pct: 20,
        key: "code:ONCE".into(),
        ..Default::default()
    };
    order(&app, 1, &d, "done");
    assert!(why("ONCE", &buy(1, "new")).is_some(), "once a person");
    assert_eq!(why("ONCE", &buy(2, "new")), None);
    // a code from before 4.1 has no rules, and an unknown one is not this function's to judge
    order(
        &app,
        1,
        &Deal {
            key: "code:OLD".into(),
            ..d
        },
        "done",
    );
    assert_eq!(why("OLD", &buy(1, "renew")), None);
    assert_eq!(why("NOPE", &buy(1, "new")), None);
}

#[test]
fn the_promised_extra_is_given_once_even_after_the_campaign_ended() {
    let app = crate::test_app();
    let u = app
        .db
        .create_user("buyer", 50.0, 30, 1, "", "", "order #1", 7)
        .unwrap();
    let id = camp(
        &app,
        json!({ "kind": "bonus", "pct": 10, "gb": 3, "days": 5 }),
    );
    let d = deal(&app, &buy(7, "new"), Own::default());
    assert_eq!((d.pct, d.bonus), (0, id));
    assert!(d.bonus_text.contains("10%") && d.bonus_text.contains("3 گیگ هدیه"));
    let oid = order(&app, 7, &d, "pending");
    app.db
        .exec("UPDATE campaigns SET state='stopped'", &[])
        .unwrap();
    let got = app
        .db
        .immediate(|c| deliver(c, oid, u.id, 50.0))
        .unwrap()
        .unwrap();
    // a tenth of 50 GB and 3 more
    assert_eq!((got.1, got.2), (8.0, 5));
    let after = app.db.user(u.id).unwrap();
    assert_eq!(after.limit_gb, 58.0);
    assert!(after.expires_at > u.expires_at + 4 * DAY);
    // an order without an extra gets none
    let plain = order(&app, 7, &Deal::default(), "pending");
    assert_eq!(
        app.db.immediate(|c| deliver(c, plain, u.id, 50.0)).unwrap(),
        None
    );
}

#[test]
fn a_gift_reaches_an_account_once_however_often_it_is_tried() {
    let app = crate::test_app();
    let u = app
        .db
        .create_user("one", 10.0, 30, 1, "", "", "", 7)
        .unwrap();
    let free = app
        .db
        .create_user("free", 0.0, 0, 1, "", "", "", 8)
        .unwrap();
    let id = camp(&app, json!({ "kind": "gift", "gb": 5, "applies": "all" }));
    let k = app.db.with(|c| get_one(c, id)).unwrap().unwrap();
    assert!(give(&app, &k, u.id, 7, now()).unwrap());
    for _ in 0..3 {
        assert!(!give(&app, &k, u.id, 7, now()).unwrap());
    }
    assert_eq!(app.db.user(u.id).unwrap().limit_gb, 15.0);
    // an account without a limit has nothing to grow: no gift, and no message about one
    assert!(!give(&app, &k, free.id, 8, now()).unwrap());
    assert_eq!(
        app.db
            .count("SELECT COUNT(*) FROM campaign_gifts WHERE told=0"),
        1
    );
}

/// Only a login of the panel, or the sales bot's admin through its bridge, reaches the campaigns; one that ran is
/// neither changed nor given again
#[tokio::test]
async fn the_admin_makes_starts_and_stops_a_campaign() {
    use tower::ServiceExt;
    let app = crate::test_app();
    let call = |m: &str, path: &str, body: Value, token: Option<String>| {
        let app = app.clone();
        let (m, path) = (m.to_string(), path.to_string());
        async move {
            let mut r = axum::http::Request::builder()
                .method(m.as_str())
                .uri(path)
                .header("content-type", "application/json");
            if let Some(t) = token {
                r = r.header("authorization", format!("Bearer {}", t));
            }
            let res = crate::api::master_router(app)
                .oneshot(r.body(axum::body::Body::from(body.to_string())).unwrap())
                .await
                .unwrap();
            let st = res.status();
            let b = axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap();
            (
                st.as_u16(),
                serde_json::from_slice::<Value>(&b).unwrap_or(Value::Null),
            )
        }
    };
    let me = || Some(crate::auth::internal_token().to_string());
    let body = json!({ "title": "یلدا", "occasion": "yalda", "kind": "gift", "gb": 5, "applies": "all", "ends": write_date(now() + DAY) });
    for (m, p) in [
        ("GET", "/api/campaigns"),
        ("POST", "/api/campaigns"),
        ("PUT", "/api/campaigns/1"),
        ("DELETE", "/api/campaigns/1"),
    ] {
        assert_eq!(call(m, p, body.clone(), None).await.0, 401, "{} {}", m, p);
    }
    let (st, v) = call("POST", "/api/campaigns", body.clone(), me()).await;
    assert_eq!(st, 200, "{}", v);
    let path = format!("/api/campaigns/{}", v["id"]);
    let (_, l) = call("GET", "/api/campaigns", Value::Null, me()).await;
    assert_eq!(l["list"][0]["phase"], "draft");
    assert_eq!(l["occasions"].as_array().unwrap().len(), OCCASIONS.len());
    assert_eq!(
        call("PUT", &path, json!({ "act": "start" }), me()).await.0,
        200
    );
    let (_, l) = call("GET", "/api/campaigns", Value::Null, me()).await;
    assert_eq!(l["list"][0]["phase"], "running");
    // running: not changed, not deleted
    let mut change = body.clone();
    change["id"] = v["id"].clone();
    assert_eq!(call("POST", "/api/campaigns", change, me()).await.0, 409);
    assert_eq!(call("DELETE", &path, Value::Null, me()).await.0, 409);
    // given: it cannot be started a second time
    app.db.exec("UPDATE campaigns SET ran=1", &[]).unwrap();
    assert_eq!(
        call("PUT", &path, json!({ "act": "stop" }), me()).await.0,
        200
    );
    assert_eq!(
        call("PUT", &path, json!({ "act": "start" }), me()).await.0,
        409
    );
    assert_eq!(call("DELETE", &path, Value::Null, me()).await.0, 200);
    assert_eq!(
        call("PUT", &path, json!({ "act": "stop" }), me()).await.0,
        409
    );
}
