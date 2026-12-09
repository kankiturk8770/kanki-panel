//! The Kanki app's API: one trial per device (409 after), strict input, the trial's offer, and (3.89) the renewal
//! handover to the bot; the app's own TON and toman purchase API is gone.
use super::*;
use axum::http::{Method, Request};
use tower::ServiceExt;

async fn call(
    app: &Arc<App>,
    m: Method,
    uri: &str,
    ip: &str,
    body: Option<&str>,
    auth: Option<&str>,
) -> (StatusCode, Value, HeaderMap) {
    let mut r = Request::builder()
        .method(m)
        .uri(uri)
        .header("content-type", "application/json")
        .header("x-forwarded-for", ip);
    if let Some(a) = auth {
        r = r.header("authorization", a);
    }
    let res = crate::api::master_router(app.clone())
        .oneshot(
            r.body(axum::body::Body::from(body.unwrap_or("").to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let st = res.status();
    let h = res.headers().clone();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (st, serde_json::from_slice(&bytes).unwrap_or(Value::Null), h)
}

fn admin(app: &App) -> String {
    let t = format!("test-admin-{}", crate::util::rand_token(16));
    app.db.exec("INSERT INTO api_tokens(name,hash,prefix,scopes,created,last_used,expires) VALUES('t',?1,'test',?2,0,0,?3)",
        &[&crate::util::sha256_hex(&t), &"admin", &(now() + 3600)]).unwrap();
    format!("Bearer {}", t)
}

fn shop(app: &App) {
    app.db.set("trial_on", "1");
    app.db.set("sales_on", "1");
    assert!(crate::shop::curated_once(&app.db));
}

#[tokio::test]
async fn a_device_gets_one_trial_and_a_second_claim_is_409() {
    let app = crate::test_app();
    shop(&app);
    let dev = r#"{"device_id":"a1b2c3d4e5f6a7b8-PIXEL-8"}"#;
    let (st, v, h) = call(
        &app,
        Method::POST,
        "/api/app/trial",
        "198.51.100.21",
        Some(dev),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{}", v);
    assert_eq!(h["cache-control"], "no-store");
    let code = v["activation_code"].as_str().unwrap().to_string();
    assert!(code.starts_with("kanki-"));
    // 3.82: the app's VIP trial is 2 GB for 48 hours by default (its own settings, not the bot's V2Ray trial)
    assert_eq!(v["quota_mb"], 2048);
    let exp = v["expires_at"].as_i64().unwrap();
    assert!(
        exp > now() + 48 * 3600 - 60 && exp <= now() + 48 * 3600 + 5,
        "{}",
        exp
    );
    // the same device again, written another way (case, spaces), from another address: refused, nothing made
    let users = app.db.users().len();
    let (st, v, _) = call(
        &app,
        Method::POST,
        "/api/app/trial",
        "198.51.100.22",
        Some(r#"{"device_id":"  A1B2C3D4E5F6A7B8-pixel-8 "}"#),
        None,
    )
    .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("already_claimed"))
    );
    assert_eq!(app.db.users().len(), users);
    // the device id itself is never stored: only its keyed hash
    let stored: String = app.db.with(|c| {
        c.query_row("SELECT device_hash FROM app_trials", [], |r| r.get(0))
            .unwrap()
    });
    assert_eq!(stored.len(), 64);
    assert!(!stored.contains("pixel") && stored != "a1b2c3d4e5f6a7b8-pixel-8");
    // a trial is never among the customers nor in their counters; it is on its own page
    let auth = admin(&app);
    let (st, list, _) = call(
        &app,
        Method::GET,
        "/api/users",
        "127.0.0.1",
        None,
        Some(&auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(list.as_array().unwrap().is_empty(), "{}", list);
    let (_, ov, _) = call(
        &app,
        Method::GET,
        "/api/overview",
        "127.0.0.1",
        None,
        Some(&auth),
    )
    .await;
    assert_eq!(
        (
            ov["users"].as_i64(),
            ov["active"].as_i64(),
            ov["online"].as_i64(),
            ov["trials"].as_i64()
        ),
        (Some(0), Some(0), Some(0), Some(1))
    );
    let (_, tr, _) = call(
        &app,
        Method::GET,
        "/api/trials",
        "127.0.0.1",
        None,
        Some(&auth),
    )
    .await;
    let t0 = &tr["trials"][0];
    assert_eq!(
        (
            t0["source"].as_str(),
            t0["device"].as_str().map(|d| d.len()),
            t0["quota_mb"].as_f64()
        ),
        (Some("app"), Some(12), Some(2048.0))
    );
    assert!(t0["left_s"].as_i64().unwrap() > 48 * 3600 - 60);
    // without a login the trials page is refused
    assert_eq!(
        call(&app, Method::GET, "/api/trials", "127.0.0.1", None, None)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    // a customer's account is never removed as a trial; the trial is
    let cust = app
        .db
        .create_user("paid1", 10.0, 30, 1, "wg", "", "", 0)
        .unwrap();
    assert_eq!(
        call(
            &app,
            Method::DELETE,
            &format!("/api/trials/{}", cust.id),
            "127.0.0.1",
            None,
            Some(&auth)
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let tid = t0["id"].as_i64().unwrap();
    assert_eq!(
        call(
            &app,
            Method::DELETE,
            &format!("/api/trials/{}", tid),
            "127.0.0.1",
            None,
            Some(&auth)
        )
        .await
        .0,
        StatusCode::OK
    );
    assert!(app.db.user(tid).is_none() && app.db.user(cust.id).is_some());
    // the device stays claimed after its trial is gone
    let (st, _, _) = call(
        &app,
        Method::POST,
        "/api/app/trial",
        "198.51.100.23",
        Some(dev),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
}

#[tokio::test]
async fn trial_input_is_checked_and_each_address_is_limited() {
    let app = crate::test_app();
    shop(&app);
    for (i, bad) in [
        r#"{"device_id":"short"}"#,
        r#"{"device_id":"abcdefghijklmnop; DROP TABLE users"}"#,
        r#"{"device_id":"abcdefghijklmnopqrst","x":1}"#,
        r#"{"id":"abcdefghijklmnopqrst"}"#,
        "not json",
        "",
    ]
    .iter()
    .enumerate()
    {
        let (st, v, _) = call(
            &app,
            Method::POST,
            "/api/app/trial",
            &format!("198.51.101.{}", i),
            Some(bad),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{}: {}", bad, v);
    }
    // a body over the limit is refused before it is read
    let huge = format!(r#"{{"device_id":"{}"}}"#, "a".repeat(8000));
    assert_eq!(
        call(
            &app,
            Method::POST,
            "/api/app/trial",
            "198.51.100.32",
            Some(&huge),
            None
        )
        .await
        .0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    // five claims an hour from one address, then 429 (even for new devices)
    for i in 0..5 {
        let d = format!(r#"{{"device_id":"rate-limit-device-{:04}"}}"#, i);
        let st = call(
            &app,
            Method::POST,
            "/api/app/trial",
            "198.51.100.33",
            Some(&d),
            None,
        )
        .await
        .0;
        assert!(st == StatusCode::OK || st == StatusCode::CONFLICT, "{}", st);
    }
    assert_eq!(
        call(
            &app,
            Method::POST,
            "/api/app/trial",
            "198.51.100.33",
            Some(r#"{"device_id":"rate-limit-device-9999"}"#),
            None
        )
        .await
        .0,
        StatusCode::TOO_MANY_REQUESTS
    );
    // plain HTTP is refused
    let r = crate::api::master_router(app.clone())
        .oneshot(
            Request::post("/api/app/trial")
                .header("x-forwarded-proto", "http")
                .header("x-forwarded-for", "198.51.100.34")
                .body(axum::body::Body::from(
                    r#"{"device_id":"abcdefghijklmnopqrst"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    // trials switched off
    app.db.set("trial_on", "0");
    assert_eq!(
        call(
            &app,
            Method::POST,
            "/api/app/trial",
            "198.51.100.35",
            Some(r#"{"device_id":"abcdefghijklmnopqrst"}"#),
            None
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
}

#[test]
fn claims_of_one_device_at_the_same_moment_make_one_trial() {
    let app = crate::test_app();
    app.db.set("trial_on", "1");
    let hash = device_hash("k".repeat(40).as_str(), "same-device-0000000").unwrap();
    let made = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                if let Ok(Claim::Made(_)) = claim_trial(&app, &hash, "198.51.100.40") {
                    made.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            });
        }
    });
    assert_eq!(made.into_inner(), 1);
    assert_eq!(
        app.db.users().iter().filter(|u| u.notes == "trial").count(),
        1
    );
    // another device is another trial; the hash is keyed (another key, another hash)
    assert!(matches!(
        claim_trial(
            &app,
            &device_hash(&"k".repeat(40), "other-device-00000").unwrap(),
            "x"
        ),
        Ok(Claim::Made(_))
    ));
    assert_ne!(
        device_hash(&"k".repeat(40), "a-device-000000000"),
        device_hash(&"j".repeat(40), "a-device-000000000")
    );
}

#[tokio::test]
async fn the_catalog_lists_only_the_four_vip_plans_and_sells_nothing_itself() {
    let app = crate::test_app();
    shop(&app);
    app.db.set("bot_username", "kanki_test_bot");
    // a wallet and a card on: the app still pays for nothing by itself (3.89)
    app.db.set("ton_on", "1");
    app.db.set("card_on", "1");
    app.db.set("card_number", "6037991234567890");
    let (st, v, _) = call(
        &app,
        Method::GET,
        "/api/app/catalog",
        "198.51.100.50",
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        (
            v["brand"].as_str(),
            v["bot_username"].as_str(),
            v["ton_enabled"].as_bool(),
            v["toman_enabled"].as_bool()
        ),
        (
            Some("KANKI VPN"),
            Some("kanki_test_bot"),
            Some(false),
            Some(false)
        )
    );
    let tomans: Vec<i64> = v["plans"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["toman"].as_i64().unwrap())
        .collect();
    // 3.78: twelve plans on sale (four a tier), the Kanki app lists only the four VIP ones
    assert_eq!(
        app.db.count("SELECT COUNT(*) FROM plans WHERE active=1"),
        12
    );
    assert_eq!(tomans, vec![190000, 270000, 470000, 680000]);
    for p in v["plans"].as_array().unwrap() {
        let svc: String = app.db.with(|c| {
            c.query_row(
                "SELECT service FROM plans WHERE id=?1",
                [p["id"].as_i64().unwrap()],
                |r| r.get(0),
            )
            .unwrap()
        });
        assert_eq!(svc, "vip");
    }
    assert_eq!(v["custom"]["margin"].as_f64(), Some(20.0));
    assert_eq!(v["apk_url"], "https://t.me/kanki_test_bot?start=app");
}

/// 3.89: the app's own purchase API is gone: an order, a quote, a status read or a toman handover is 404 and writes
/// nothing (an old app sees `ton_enabled`/`toman_enabled` false and never offers them)
#[tokio::test]
async fn the_apps_old_purchase_paths_are_gone() {
    let app = crate::test_app();
    shop(&app);
    app.db.set("bot_username", "kanki_test_bot");
    let pid = listed_plans(&app)[0].id;
    let b = format!(
        r#"{{"device_id":"order-device-000001","plan_id":{},"new_account":true}}"#,
        pid
    );
    for path in [
        "/api/app/orders",
        "/api/app/quote",
        "/api/app/orders/abcdefghijklmnopqrstuvwx/status",
        "/api/app/toman-intent",
        "/api/app/toman-intent/status",
    ] {
        let (st, _, _) = call(&app, Method::POST, path, "198.51.100.52", Some(&b), None).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{}", path);
    }
    assert_eq!(app.db.count("SELECT COUNT(*) FROM app_orders"), 0);
    assert_eq!(app.db.count("SELECT COUNT(*) FROM app_intents"), 0);
}

/// 3.89: «renew» in the app: a short single-use token for the bot, bound to the code's own account; the link carries
/// no code and no price. Strict input; closed sales, no bot and an unknown code are refused and write nothing.
#[tokio::test]
async fn a_renewal_handover_is_a_single_use_token_for_the_codes_account() {
    let app = crate::test_app();
    shop(&app);
    let u = app
        .db
        .create_user("auto", 10.0, 30, 1, "wg,awg,hy2,xray", "", "", 0)
        .unwrap();
    let code = u.sub_code();
    let req = |b: String| {
        let app = app.clone();
        async move {
            call(
                &app,
                Method::POST,
                "/api/app/renew",
                "198.51.100.60",
                Some(&b),
                None,
            )
            .await
        }
    };
    let good = format!(
        r#"{{"activation_code":"{}","device_id":"renew-device-0000001"}}"#,
        code
    );
    // no bot known yet
    assert_eq!(req(good.clone()).await.0, StatusCode::SERVICE_UNAVAILABLE);
    app.db.set("bot_username", "kanki_test_bot");
    for (bad, want) in [
        ("{}".to_string(), StatusCode::BAD_REQUEST),
        ("x".to_string(), StatusCode::BAD_REQUEST),
        (
            format!(r#"{{"activation_code":"{}","plan_id":1}}"#, code),
            StatusCode::BAD_REQUEST,
        ),
        (
            format!(r#"{{"activation_code":"{}","device_id":"short"}}"#, code),
            StatusCode::BAD_REQUEST,
        ),
        (
            r#"{"activation_code":"kanki-9999-000000000000000"}"#.to_string(),
            StatusCode::NOT_FOUND,
        ),
        (
            format!(r#"{{"activation_code":"{}"}}"#, "9".repeat(200)),
            StatusCode::NOT_FOUND,
        ),
    ] {
        assert_eq!(req(bad.clone()).await.0, want, "{}", bad);
    }
    app.db.set("sales_on", "0");
    assert_eq!(req(good.clone()).await.0, StatusCode::FORBIDDEN);
    app.db.set("sales_on", "1");
    assert_eq!(
        app.db.count("SELECT COUNT(*) FROM app_intents"),
        0,
        "a refused request writes nothing"
    );
    let (st, v, _) = req(good.clone()).await;
    assert_eq!(st, StatusCode::OK, "{}", v);
    let link = v["bot_deep_link"].as_str().unwrap();
    let token = link
        .strip_prefix("https://t.me/kanki_test_bot?start=rn_")
        .unwrap();
    assert!(valid_intent_token(token));
    assert!(!link.contains(&code) && !link.contains(code.rsplit('-').next().unwrap()));
    assert!(v["expires_at"].as_i64().unwrap() > now());
    // the bot takes it once: the account and no offer (this device took no trial)
    assert_eq!(take_renew(&app, token), Some((u.id, 0)));
    assert_eq!(take_renew(&app, token), None, "a second use");
    // an expired one, a made-up one, or an old plan handover (plan_id ≠ 0) is never taken as a renewal
    let (_, v2, _) = req(good.clone()).await;
    let t2 = v2["bot_deep_link"]
        .as_str()
        .unwrap()
        .rsplit("rn_")
        .next()
        .unwrap()
        .to_string();
    app.db
        .exec(
            "UPDATE app_intents SET exp=?1 WHERE token=?2",
            &[&(now() - 1), &t2],
        )
        .unwrap();
    assert_eq!(take_renew(&app, &t2), None);
    assert_eq!(take_renew(&app, "AAAAAAAAAAAAAAAAAAAAAA"), None);
    assert_eq!(take_renew(&app, "short"), None);
    app.db.exec("INSERT INTO app_intents(token,plan_id,target,created,exp) VALUES('PPPPPPPPPPPPPPPPPPPPPP',1,?1,?2,?3)", &[&u.id, &now(), &(now() + 600)]).unwrap();
    assert_eq!(take_renew(&app, "PPPPPPPPPPPPPPPPPPPPPP"), None);
    // the bare digits of the code name the same account
    let bare = code.rsplit('-').next().unwrap().to_string();
    let (st, v3, _) = req(format!(r#"{{"activation_code":"{}"}}"#, bare)).await;
    assert_eq!(st, StatusCode::OK, "{}", v3);
    let t3 = v3["bot_deep_link"]
        .as_str()
        .unwrap()
        .rsplit("rn_")
        .next()
        .unwrap()
        .to_string();
    assert_eq!(take_renew(&app, &t3).map(|x| x.0), Some(u.id));
}

/// Two taps on the same bot link at the same moment: one renewal handover, never two
#[test]
fn a_renewal_token_is_taken_once_under_a_race() {
    let app = crate::test_app();
    let u = app
        .db
        .create_user("auto", 10.0, 30, 1, "wg,awg,hy2,xray", "", "", 0)
        .unwrap();
    app.db.exec("INSERT INTO app_intents(token,plan_id,target,created,exp) VALUES('RRRRRRRRRRRRRRRRRRRRRR',0,?1,?2,?3)", &[&u.id, &now(), &(now() + 600)]).unwrap();
    let got: Vec<Option<(i64, i64)>> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..8)
            .map(|_| s.spawn(|| take_renew(&app, "RRRRRRRRRRRRRRRRRRRRRR")))
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(got.iter().filter(|x| x.is_some()).count(), 1);
}

#[test]
fn unpaid_purchases_go_by_themselves_and_receipts_stay() {
    let app = crate::test_app();
    let t = now();
    for (st, age) in [
        ("waiting", UNPAID_TTL + 60),
        ("waiting", 60),
        ("pending", UNPAID_TTL + 60),
        ("done", UNPAID_TTL + 60),
    ] {
        app.db.exec("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created) VALUES(1,1,'new',0,'ton','1',?1,'','',?2)", &[&st, &(t - age)]).unwrap();
    }
    app.db.exec("INSERT INTO app_orders(public_id,plan_id,toman,ton_nano,memo,wallet,status,created) VALUES('A',1,1,'1','M1','0:A','pending',?1),('B',1,1,'1','M2','0:A','pending',?2),('C',1,1,'1','M3','0:A','paid',?1)",
        &[&(t - UNPAID_TTL - 60), &(t - 60)]).unwrap();
    assert_eq!(sweep(&app, t), 2);
    let left: Vec<(String, i64)> = app.db.with(|c| {
        let mut s = c
            .prepare("SELECT status, created FROM orders ORDER BY id")
            .unwrap();
        let v = s
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .flatten()
            .collect();
        v
    });
    assert_eq!(
        left.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
        vec!["waiting", "pending", "done"],
        "a fresh unpaid order and every receipt / delivered order stay"
    );
    let apps: Vec<String> = app.db.with(|c| {
        let mut s = c
            .prepare("SELECT public_id FROM app_orders ORDER BY id")
            .unwrap();
        let v = s.query_map([], |r| r.get(0)).unwrap().flatten().collect();
        v
    });
    assert_eq!(apps, vec!["B", "C"]);
}

/// 3.82: the app's step-2 summary reads the price before anything is bought: the same numbers an order of that plan
/// gets (toman after the discount, the rates, the TON amount), and it makes no order and spends no discount use.

#[tokio::test]
async fn the_trial_offer_is_the_devices_own_and_priced_here() {
    let app = crate::test_app();
    shop(&app);
    let dev = "a1b2c3d4e5f6a7b8-PIXEL-8";
    let (st, _, _) = call(
        &app,
        Method::POST,
        "/api/app/trial",
        "198.51.100.30",
        Some(&format!(r#"{{"device_id":"{}"}}"#, dev)),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ends: i64 = app.db.with(|c| {
        c.query_row("SELECT expires FROM app_trials", [], |r| r.get(0))
            .unwrap()
    });
    let offer = |d: &str| {
        let app = app.clone();
        let b = format!(r#"{{"device_id":"{}"}}"#, d);
        async move {
            call(
                &app,
                Method::POST,
                "/api/app/offer",
                "198.51.100.31",
                Some(&b),
                None,
            )
            .await
        }
    };
    // the device's offer: 15 %, until 24 h after the trial, every listed plan priced here
    let (st, v, _) = offer(dev).await;
    assert_eq!(st, StatusCode::OK, "{}", v);
    assert_eq!(
        (v["pct"].as_i64(), v["until"].as_i64()),
        (Some(15), Some(ends + 24 * 3600)),
        "{}",
        v
    );
    let plans = listed_plans(&app);
    let got: Vec<(i64, i64, i64)> = v["plans"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["id"].as_i64().unwrap(),
                p["toman"].as_i64().unwrap(),
                p["offer_toman"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        plans
            .iter()
            .map(|p| (p.id, p.toman, discounted(p.toman, 15)))
            .collect::<Vec<_>>()
    );
    // the same device written another way is the same device; another (never claimed, or made up) gets nothing
    assert_eq!(
        offer("  A1B2C3D4E5F6A7B8-pixel-8 ").await.1["pct"].as_i64(),
        Some(15)
    );
    assert_eq!(
        offer("ffffffffffffffff-OTHER-1").await.1["pct"].as_i64(),
        Some(0)
    );
    for bad in [
        r#"{}"#,
        r#"{"device_id":"short"}"#,
        r#"{"device_id":"a1b2c3d4e5f6a7b8-PIXEL-8","pct":90}"#,
        "x",
    ] {
        assert_eq!(
            call(
                &app,
                Method::POST,
                "/api/app/offer",
                "198.51.100.31",
                Some(bad),
                None
            )
            .await
            .0,
            StatusCode::BAD_REQUEST,
            "{}",
            bad
        );
    }
    // the renewal handover carries the percent to the bot (and none for another device)
    app.db.set("bot_username", "KankiBot");
    let u = app
        .db
        .create_user("auto", 10.0, 30, 1, "wg,awg,hy2,xray", "", "", 0)
        .unwrap();
    for (d, want) in [(dev, 15), ("ffffffffffffffff-OTHER-1", 0)] {
        let (st, v, _) = call(
            &app,
            Method::POST,
            "/api/app/renew",
            "198.51.100.34",
            Some(&format!(
                r#"{{"activation_code":"{}","device_id":"{}"}}"#,
                u.sub_code(),
                d
            )),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{}", v);
        let t = v["bot_deep_link"]
            .as_str()
            .unwrap()
            .rsplit("rn_")
            .next()
            .unwrap()
            .to_string();
        assert_eq!(take_renew(&app, &t), Some((u.id, want)));
    }
    // the admin's switch and window: 0 % = off; 24 h after the trial's end it is over
    app.db.set("app_offer_pct", "0");
    assert_eq!(offer(dev).await.1["pct"].as_i64(), Some(0));
    app.db.set("app_offer_pct", "15");
    app.db
        .exec(
            "UPDATE app_trials SET expires=?1",
            &[&(now() - 24 * 3600 - 5)],
        )
        .unwrap();
    assert_eq!(offer(dev).await.1["pct"].as_i64(), Some(0));
    app.db
        .exec("UPDATE app_trials SET expires=?1", &[&(now() - 23 * 3600)])
        .unwrap();
    assert_eq!(
        offer(dev).await.1["pct"].as_i64(),
        Some(15),
        "still inside the 24 h after the trial"
    );
}

/// A finished trial is kept while an app renewal handover of it is still open
#[test]
fn a_trial_with_an_open_renewal_handover_stays() {
    let app = crate::test_app();
    shop(&app);
    let hash = device_hash(&"k".repeat(40), "open-order-device-01").unwrap();
    let Ok(Claim::Made(t)) = claim_trial(&app, &hash, "x") else {
        panic!("no trial")
    };
    app.db
        .exec(
            "UPDATE users SET expires_at=?1 WHERE id=?2",
            &[&(now() - 10), &t.id],
        )
        .unwrap();
    assert_eq!(app.db.finished_trials().len(), 1);
    app.db.exec("INSERT INTO app_intents(token,plan_id,target,created,exp) VALUES('TTTTTTTTTTTTTTTTTTTTTT',0,?1,?2,?3)", &[&t.id, &now(), &(now() + 600)]).unwrap();
    assert!(
        app.db.finished_trials().is_empty(),
        "a renewal handover of it is still open"
    );
    app.db
        .exec("UPDATE app_intents SET exp=?1", &[&(now() - 1)])
        .unwrap();
    assert_eq!(app.db.finished_trials().len(), 1);
}

/// 3.85: an unpaid bot order is dropped only after its own way of paying expired (NOWPayments 48 h, others a day,
/// TON six hours)
#[test]
fn unpaid_bot_orders_go_after_their_own_payment_time() {
    let app = crate::test_app();
    let t = now();
    for (m, age) in [
        ("np", 30 * 3600),
        ("np", 49 * 3600),
        ("zp", 12 * 3600),
        ("stars", 25 * 3600),
        ("ton", 7 * 3600),
        ("ton", 3600),
    ] {
        app.db.exec("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created) VALUES(1,1,'new',0,?1,'1','waiting','','',?2)", &[&m, &(t - age)]).unwrap();
    }
    assert_eq!(sweep(&app, t), 3);
    let left: Vec<String> = app.db.with(|c| {
        let mut s = c.prepare("SELECT method FROM orders ORDER BY id").unwrap();
        let v = s.query_map([], |r| r.get(0)).unwrap().flatten().collect();
        v
    });
    assert_eq!(left, vec!["np", "zp", "ton"]);
}
