//! The Kanki app's API: one trial per device (409 after), strict input, the toman handover token, and TON orders
//! settled only by a real, matching, never-used payment on the chain.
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

const WALLET: &str = "0:83DFD552E63729B472FCBCC8C45EBCC6691702558B68EC7527E1BA403A0F31A8";

/// A wallet that takes TON, and today's rates already read (no market is asked in a test)
fn ton_on(app: &App) {
    app.db.set("ton_on", "1");
    app.db.set("ton_address", WALLET);
    app.db.set("rate_usd_toman", "100000");
    app.db.set("rate_ton_usd", "2");
    app.db.set("rate_at", &now().to_string());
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
async fn the_catalog_lists_only_the_four_vip_plans() {
    let app = crate::test_app();
    shop(&app);
    app.db.set("bot_username", "kanki_test_bot");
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
            v["ton_enabled"].as_bool()
        ),
        (Some("KANKI VPN"), Some("kanki_test_bot"), Some(false))
    );
    let tomans: Vec<i64> = v["plans"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["toman"].as_i64().unwrap())
        .collect();
    // 3.78: twelve plans on sale (four a tier), the Kanki app's store sells only the four VIP ones
    assert_eq!(
        app.db.with(|c| c
            .query_row("SELECT COUNT(*) FROM plans WHERE active=1", [], |r| r
                .get::<_, i64>(0))
            .unwrap()),
        12
    );
    assert_eq!(tomans, vec![190000, 270000, 470000, 680000]);
    let ids: Vec<i64> = v["plans"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_i64().unwrap())
        .collect();
    for id in &ids {
        let svc: String = app.db.with(|c| {
            c.query_row("SELECT service FROM plans WHERE id=?1", [id], |r| r.get(0))
                .unwrap()
        });
        assert_eq!(svc, "vip");
    }
    // a BASIC or PRO plan cannot be ordered from the app by its id either
    let basic: i64 = app.db.with(|c| {
        c.query_row(
            "SELECT id FROM plans WHERE active=1 AND service='basic' ORDER BY toman LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap()
    });
    ton_on(&app);
    let (st, _, _) = call(
        &app,
        Method::POST,
        "/api/app/orders",
        "198.51.100.51",
        Some(&format!(
            r#"{{"device_id":"order-device-000001","plan_id":{},"new_account":true}}"#,
            basic
        )),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert_eq!(v["custom"]["margin"].as_f64(), Some(20.0));
    assert_eq!(v["apk_url"], "https://t.me/kanki_test_bot?start=app");
    assert_eq!(
        call(
            &app,
            Method::GET,
            "/api/app/catalog",
            "198.51.100.50",
            None,
            None
        )
        .await
        .1["ton_enabled"],
        true
    );
}

#[tokio::test]
async fn a_toman_intent_is_a_short_single_use_token_with_no_code_or_price_in_the_link() {
    let app = crate::test_app();
    shop(&app);
    let pid = listed_plans(&app)[1].id;
    // no bot known yet: nothing to hand over to
    assert_eq!(
        call(
            &app,
            Method::POST,
            "/api/app/toman-intent",
            "198.51.100.60",
            Some(&format!(
                r#"{{"device_id":"dev-aaaaaaaaaaaaaaaa","plan_id":{}}}"#,
                pid
            )),
            None
        )
        .await
        .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    app.db.set("bot_username", "kanki_test_bot");
    // 3.84.1: a handover is bound to the device that makes it: none, or a malformed one, is refused
    for bad in [
        format!(r#"{{"plan_id":{}}}"#, pid),
        format!(r#"{{"plan_id":{},"device_id":"x"}}"#, pid),
        format!(
            r#"{{"plan_id":{},"device_id":"<script>alert(1)</script>xx"}}"#,
            pid
        ),
    ] {
        let (st, v, _) = call(
            &app,
            Method::POST,
            "/api/app/toman-intent",
            "198.51.100.62",
            Some(&bad),
            None,
        )
        .await;
        assert_eq!(
            (st, v["error"].as_str()),
            (StatusCode::BAD_REQUEST, Some("invalid_device_id")),
            "{}",
            bad
        );
    }
    let u = app
        .db
        .create_user("renew1", 10.0, 30, 1, "wg", "", "", 0)
        .unwrap();
    let body = format!(
        r#"{{"device_id":"dev-aaaaaaaaaaaaaaaa","plan_id":{},"activation_code":"{}"}}"#,
        pid,
        u.sub_code()
    );
    let (st, v, _) = call(
        &app,
        Method::POST,
        "/api/app/toman-intent",
        "198.51.100.60",
        Some(&body),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{}", v);
    let link = v["bot_deep_link"].as_str().unwrap();
    let token = link
        .strip_prefix("https://t.me/kanki_test_bot?start=pay_")
        .unwrap();
    assert!(valid_intent_token(token) && link.len() < 80);
    assert!(
        !link.contains(&u.code) && !link.contains("185000") && !link.contains("kanki-"),
        "{}",
        link
    );
    // taken once: (plan, the account to renew); never again
    assert_eq!(take_intent(&app, token), Some((pid, u.id, 0)));
    assert_eq!(take_intent(&app, token), None);
    // an expired one, a made-up one, a wrong-shaped one: nothing
    let (_, v, _) = call(
        &app,
        Method::POST,
        "/api/app/toman-intent",
        "198.51.100.60",
        Some(&format!(
            r#"{{"device_id":"dev-aaaaaaaaaaaaaaaa","plan_id":{}}}"#,
            pid
        )),
        None,
    )
    .await;
    let t2 = v["intent_token"].as_str().unwrap().to_string();
    app.db
        .exec(
            "UPDATE app_intents SET exp=?1 WHERE token=?2",
            &[&(now() - 1), &t2],
        )
        .unwrap();
    assert_eq!(take_intent(&app, &t2), None);
    assert_eq!(take_intent(&app, "AAAAAAAAAAAAAAAAAAAAAA"), None);
    assert_eq!(take_intent(&app, "x' OR 1=1 --"), None);
    // someone else's code, a retired plan, both a plan and a custom size: refused
    let bad_code = format!(
        r#"{{"device_id":"dev-aaaaaaaaaaaaaaaa","plan_id":{},"activation_code":"kanki-{}-0000000000000"}}"#,
        pid, u.id
    );
    assert_eq!(
        call(
            &app,
            Method::POST,
            "/api/app/toman-intent",
            "198.51.100.61",
            Some(&bad_code),
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    app.db
        .exec("UPDATE plans SET active=0 WHERE id=?1", &[&pid])
        .unwrap();
    assert_eq!(
        call(
            &app,
            Method::POST,
            "/api/app/toman-intent",
            "198.51.100.61",
            Some(&format!(
                r#"{{"device_id":"dev-aaaaaaaaaaaaaaaa","plan_id":{}}}"#,
                pid
            )),
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &app,
            Method::POST,
            "/api/app/toman-intent",
            "198.51.100.61",
            Some(&format!(
                r#"{{"device_id":"dev-aaaaaaaaaaaaaaaa","plan_id":{},"gb":30,"days":30}}"#,
                pid
            )),
            None
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    // a custom size is priced here (the app never sends a price)
    let (st, v, _) = call(
        &app,
        Method::POST,
        "/api/app/toman-intent",
        "198.51.100.61",
        Some(r#"{"device_id":"dev-aaaaaaaaaaaaaaaa","gb":30,"days":30,"users":1,"toman":1}"#),
        None,
    )
    .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalid_body"))
    );
    let (st, v, _) = call(
        &app,
        Method::POST,
        "/api/app/toman-intent",
        "198.51.100.61",
        Some(r#"{"device_id":"dev-aaaaaaaaaaaaaaaa","gb":30,"days":30,"users":1}"#),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{}", v);
    let (cp, _, _) = take_intent(&app, v["intent_token"].as_str().unwrap()).unwrap();
    let t: i64 = app.db.with(|c| {
        c.query_row("SELECT toman FROM plans WHERE id=?1", [cp], |r| r.get(0))
            .unwrap()
    });
    assert_eq!(
        t,
        crate::shop::pricing(&app.db).price("vip", 30.0, 30, 1, true)
    );
}

fn tx(hash: &str, nano: u128, comment: &str, at: i64, account: &str) -> TonIn {
    TonIn {
        hash: hash.into(),
        nano,
        comment: comment.into(),
        at,
        account: account.into(),
    }
}

fn order(id: i64, created: i64) -> AppOrder {
    AppOrder {
        id,
        plan_id: 0,
        target: 0,
        discount: String::new(),
        offer_dev: String::new(),
        ton_nano: 1_250_000_000,
        memo: format!("KANKI-APP-MEMO{}", id),
        wallet: WALLET.into(),
        created,
    }
}

#[test]
fn only_a_matching_payment_settles_an_order() {
    let t = now();
    let o = order(1, t);
    let never = |_: &str| false;
    let good = tx("h-good", 1_250_000_000, "KANKI-APP-MEMO1", t + 60, WALLET);
    // underpaid by one nanoTON, another memo, a memo in other case, another wallet, too late, before the order
    for bad in [
        tx("h1", 1_249_999_999, "KANKI-APP-MEMO1", t + 60, WALLET),
        tx("h2", 9_000_000_000, "KANKI-APP-MEMO2", t + 60, WALLET),
        tx("h3", 1_250_000_000, "kanki-app-memo1", t + 60, WALLET),
        tx(
            "h4",
            1_250_000_000,
            "KANKI-APP-MEMO1",
            t + 60,
            "0:0000000000000000000000000000000000000000000000000000000000000001",
        ),
        tx(
            "h5",
            1_250_000_000,
            "KANKI-APP-MEMO1",
            t + PRICE_TTL + 1,
            WALLET,
        ),
        tx("h6", 1_250_000_000, "KANKI-APP-MEMO1", t - 600, WALLET),
        tx("", 1_250_000_000, "KANKI-APP-MEMO1", t + 60, WALLET),
    ] {
        assert!(
            match_payment(&o, std::slice::from_ref(&bad), &never).is_none(),
            "{:?}",
            bad
        );
    }
    assert_eq!(
        match_payment(&o, std::slice::from_ref(&good), &never).map(|x| x.hash.as_str()),
        Some("h-good")
    );
    // more than the price is fine; a hash that already paid something is not
    let more = tx("h-more", 2_000_000_000, " KANKI-APP-MEMO1 ", t + 60, WALLET);
    assert!(match_payment(&o, std::slice::from_ref(&more), &never).is_some());
    assert!(match_payment(&o, &[good], &|h: &str| h == "h-good").is_none());
}

#[test]
fn a_bounced_or_unfinished_transaction_never_counts() {
    let base = |finality: &str, bounced: bool, out: bool, bounce_ok: bool| {
        json!({"transactions": [{
            "hash": "aGFzaA==", "account": WALLET, "now": now(), "finality": finality,
            "in_msg": {"source": "0:AA", "destination": WALLET, "value": "1250000000", "bounced": bounced,
                "message_content": {"decoded": {"type": "text_comment", "comment": "KANKI-APP-MEMO1"}}},
            "out_msgs": if out { json!([{"value": "1250000000"}]) } else { json!([]) },
            "description": {"aborted": bounce_ok, "bounce": if bounce_ok { json!({"type": "ok"}) } else { json!(null) }, "credit_ph": {"credit": "1250000000"}},
        }]})
    };
    assert_eq!(
        crate::pay::incoming(&base("finalized", false, false, false)).len(),
        1
    );
    for v in [
        base("confirmed", false, false, false),
        base("finalized", true, false, false),
        base("finalized", false, true, false),
        base("finalized", false, false, true),
    ] {
        let txs = crate::pay::incoming(&v);
        assert!(
            match_payment(&order(1, now()), &txs, &|_| false).is_none(),
            "{}",
            v
        );
    }
}

#[tokio::test]
async fn an_order_is_paid_once_by_one_transaction_and_the_status_is_read_only() {
    let app = crate::test_app();
    shop(&app);
    ton_on(&app);
    let pid = listed_plans(&app)[0].id;
    // the client must say which account (or a new one), and may never send a price
    for bad in [
        format!(r#"{{"plan_id":{}}}"#, pid),
        format!(
            r#"{{"plan_id":{},"new_account":true,"activation_code":"kanki-1-2"}}"#,
            pid
        ),
        format!(r#"{{"plan_id":{},"new_account":true,"ton_nano":1}}"#, pid),
    ] {
        assert_eq!(
            call(
                &app,
                Method::POST,
                "/api/app/orders",
                "198.51.100.70",
                Some(&bad),
                None
            )
            .await
            .0,
            StatusCode::BAD_REQUEST,
            "{}",
            bad
        );
    }
    assert_eq!(call(&app, Method::POST, "/api/app/orders", "198.51.100.70", Some(&format!(r#"{{"device_id":"order-device-000001","plan_id":{},"activation_code":"kanki-77-123456789012345"}}"#, pid)), None).await.0, StatusCode::NOT_FOUND);
    let (st, a, _) = call(
        &app,
        Method::POST,
        "/api/app/orders",
        "198.51.100.70",
        Some(&format!(
            r#"{{"device_id":"order-device-000001","plan_id":{},"new_account":true}}"#,
            pid
        )),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{}", a);
    // 190,000 toman (the cheapest VIP plan) at 100,000 a dollar and 2 dollars a TON: 0.95 TON, rounded up for the owner
    assert_eq!(
        (
            a["ton_nano"].as_str(),
            a["ton_amount"].as_str(),
            a["wallet_address"].as_str()
        ),
        (Some("950000000"), Some("0.95"), Some(WALLET))
    );
    // the rates it was priced at, exactly the panel's cached ones (never the client's)
    assert_eq!(
        (
            a["amount_toman"].as_i64(),
            a["usd_amount"].as_f64(),
            a["usd_toman_rate"].as_i64(),
            a["ton_usd_rate"].as_f64()
        ),
        (Some(190_000), Some(1.9), Some(100_000), Some(2.0))
    );
    let memo = a["memo"].as_str().unwrap().to_string();
    assert!(
        memo.starts_with("KANKI-APP-")
            && a["tonkeeper_uri"]
                .as_str()
                .unwrap()
                .ends_with(&format!("amount=950000000&text={}", memo))
    );
    let oid = a["order_id"].as_str().unwrap().to_string();
    let (_, b, _) = call(
        &app,
        Method::POST,
        "/api/app/orders",
        "198.51.100.70",
        Some(&format!(
            r#"{{"device_id":"order-device-000001","plan_id":{},"new_account":true}}"#,
            pid
        )),
        None,
    )
    .await;
    assert_ne!(b["memo"], a["memo"]);
    // uneven cached rates: the fields are rounded for showing, and agree with the nanoTON priced at the exact ones
    app.db.set("rate_usd_toman", "98765.4");
    app.db.set("rate_ton_usd", "3.45678");
    app.db.set("rate_at", &now().to_string());
    let (st, r, _) = call(&app, Method::POST, "/api/app/orders", "198.51.100.70", Some(&format!(r#"{{"device_id":"order-device-000001","plan_id":{},"new_account":true,"usd_toman_rate":1,"ton_usd_rate":1}}"#, pid)), None).await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "a client rate is refused: {}",
        r
    );
    let (st, r, _) = call(
        &app,
        Method::POST,
        "/api/app/orders",
        "198.51.100.70",
        Some(&format!(
            r#"{{"device_id":"order-device-000001","plan_id":{},"new_account":true}}"#,
            pid
        )),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{}", r);
    assert_eq!(
        (
            r["amount_toman"].as_i64(),
            r["toman"].as_i64(),
            r["usd_amount"].as_f64(),
            r["usd_toman_rate"].as_i64(),
            r["ton_usd_rate"].as_f64()
        ),
        (
            Some(190_000),
            Some(190_000),
            Some(1.92),
            Some(98_765),
            Some(3.457)
        )
    );
    let nano: u64 = r["ton_nano"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        nano,
        ((190_000.0 / (98_765.4 * 3.45678) * 1000.0f64).ceil() as u64) * 1_000_000
    );
    assert_eq!(
        r["ton_amount"].as_str(),
        Some(crate::pay::ton_text(nano).as_str())
    );
    let shown = r["usd_amount"].as_f64().unwrap() / r["ton_usd_rate"].as_f64().unwrap();
    assert!(
        (nano as f64 / 1e9 - shown).abs() < 0.002,
        "{} TON vs {} shown",
        nano as f64 / 1e9,
        shown
    );
    let saved: (i64, String) = app.db.with(|c| {
        c.query_row(
            "SELECT toman, ton_nano FROM app_orders WHERE public_id=?1",
            [r["order_id"].as_str().unwrap()],
            |x| Ok((x.get(0)?, x.get(1)?)),
        )
        .unwrap()
    });
    assert_eq!(saved, (190_000, nano.to_string()));
    // the status is only read, and only by the device that made the order: a client field is refused, a GET is not
    // a route, another device (or none) gets 404 as if there were no order
    let mine = r#"{"device_id":"order-device-000001"}"#;
    let status_of = |id: String, body: &'static str| {
        let app = app.clone();
        async move {
            call(
                &app,
                Method::POST,
                &format!("/api/app/orders/{}/status", id),
                "198.51.100.71",
                Some(body),
                None,
            )
            .await
        }
    };
    assert_eq!(
        status_of(
            oid.clone(),
            r#"{"device_id":"order-device-000001","status":"paid"}"#
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            &app,
            Method::GET,
            &format!("/api/app/orders/{}/status", oid),
            "198.51.100.71",
            None,
            None
        )
        .await
        .0,
        StatusCode::METHOD_NOT_ALLOWED
    );
    for other in [
        r#"{"device_id":"order-device-000002"}"#,
        r#"{"device_id":"short"}"#,
    ] {
        assert_eq!(
            status_of(oid.clone(), other).await.0,
            StatusCode::NOT_FOUND,
            "{}",
            other
        );
    }
    let (_, s, _) = status_of(oid.clone(), mine).await;
    assert_eq!(
        (s["status"].as_str(), s.get("activation_code")),
        (Some("pending"), None)
    );
    assert!(
        [
            "amount_toman",
            "usd_amount",
            "usd_toman_rate",
            "ton_usd_rate"
        ]
        .iter()
        .all(|k| s.get(k).is_none()),
        "the status reads no rates: {}",
        s
    );
    assert_eq!(
        status_of("AAAAAAAAAAAAAAAAAAAAAAAA".into(), mine).await.0,
        StatusCode::NOT_FOUND
    );
    let list = pending_orders(&app);
    let (oa, ob) = (
        list.iter().find(|o| o.memo == memo).unwrap().clone(),
        list.iter().find(|o| o.memo != memo).unwrap().clone(),
    );
    // the payment of order A: settles A once; the very same transaction never settles B (even with B's memo forged
    // into a copy), and a second settle of A changes nothing
    let pay = tx("dHgtaGFzaC1h", 950_000_000, &memo, now(), WALLET);
    let u = settle(&app, &oa, &pay).unwrap().expect("delivered");
    assert_eq!(
        (u.tier().as_str(), u.limit_gb, u.notes.as_str()),
        ("vip", 50.0, format!("app order #{}", oa.id).as_str())
    );
    assert!(settle(&app, &oa, &pay).unwrap().is_none());
    let forged = tx("dHgtaGFzaC1h", 950_000_000, &ob.memo, now(), WALLET);
    assert!(
        match_payment(&ob, std::slice::from_ref(&forged), &|h| tx_used(&app, h)).is_none(),
        "a used hash is never matched again"
    );
    assert!(settle(&app, &ob, &forged).unwrap().is_none(), "nor settled");
    let st_b: String = app.db.with(|c| {
        c.query_row("SELECT status FROM app_orders WHERE id=?1", [ob.id], |r| {
            r.get(0)
        })
        .unwrap()
    });
    assert_eq!(st_b, "pending");
    // a hash a bot order already used (the shared ledger) pays no app order either
    app.db
        .with(|c| crate::db::txn::use_payment(c, "Ym90LWhhc2g=", "ton", 99))
        .unwrap();
    assert!(settle(
        &app,
        &ob,
        &tx("Ym90LWhhc2g=", 950_000_000, &ob.memo, now(), WALLET)
    )
    .unwrap()
    .is_none());
    // the status now carries the account; the account is a customer's (not a trial)
    let (_, s, _) = status_of(oid.clone(), mine).await;
    assert_eq!(
        (s["status"].as_str(), s["activation_code"].as_str()),
        (Some("paid"), Some(u.sub_code().as_str()))
    );
    // for a day only, and never after the code was made again or the account removed
    app.db
        .exec(
            "UPDATE app_orders SET reveal_until=?1 WHERE id=?2",
            &[&(now() - 1), &oa.id],
        )
        .unwrap();
    let (_, s, _) = status_of(oid.clone(), mine).await;
    assert_eq!(
        (s["status"].as_str(), s.get("activation_code")),
        (Some("paid"), None)
    );
    app.db
        .exec(
            "UPDATE app_orders SET reveal_until=?1 WHERE id=?2",
            &[&(now() + 600), &oa.id],
        )
        .unwrap();
    crate::api::user_action(&app, u.id, "regen", &Value::Null).unwrap();
    assert_eq!(
        status_of(oid.clone(), mine).await.1.get("activation_code"),
        None,
        "a code made again is not shown"
    );
    app.db
        .exec(
            "UPDATE app_orders SET reveal_until=?1 WHERE id=?2",
            &[&(now() + 600), &oa.id],
        )
        .unwrap();
    crate::api::delete_user(&app, u.id).unwrap();
    assert_eq!(
        status_of(oid.clone(), mine).await.1.get("activation_code"),
        None,
        "a removed account is not shown"
    );
    // the UNIQUE constraint holds by itself too
    assert!(app
        .db
        .exec(
            "UPDATE app_orders SET tx_hash='dHgtaGFzaC1h' WHERE id=?1",
            &[&ob.id]
        )
        .is_err());
}

#[tokio::test]
async fn a_renewal_order_extends_the_code_s_own_account_and_a_trial_becomes_a_customer() {
    let app = crate::test_app();
    shop(&app);
    ton_on(&app);
    let hash = device_hash(&"k".repeat(40), "renew-device-0000000").unwrap();
    let Ok(Claim::Made(t)) = claim_trial(&app, &hash, "x") else {
        panic!("no trial")
    };
    let pid = listed_plans(&app)[3].id;
    let (st, a, _) = call(
        &app,
        Method::POST,
        "/api/app/orders",
        "198.51.100.80",
        Some(&format!(
            r#"{{"device_id":"order-device-000001","plan_id":{},"activation_code":"{}"}}"#,
            pid,
            t.sub_code()
        )),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{}", a);
    let o = pending_orders(&app).into_iter().next().unwrap();
    assert_eq!(o.target, t.id);
    let u = settle(
        &app,
        &o,
        &tx("cmVuZXc=", o.ton_nano, &o.memo, now(), WALLET),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        (u.id, u.notes.as_str(), u.max_conn, u.tier()),
        (t.id, "", 3, crate::access::Tier::Vip)
    );
    assert!(u.limit_gb >= 100.0 && u.expires_at > now() + 29 * 86400);
    assert!(app.db.finished_trials().is_empty());
}

/// 3.84: the app reads its toman handover by its own token: pending (no code) until the order is delivered, then paid
/// with exactly the delivered account's code; rejected after a turned-down receipt. 3.84.1: only the device that made
/// the token gets any answer: the token alone (seen in a Telegram link), another device, or a malformed body get 404/400.
/// The old «back to the app» page is gone.
#[tokio::test]
async fn the_app_reads_its_toman_purchase_by_its_token_on_its_own_device_only() {
    let app = crate::test_app();
    shop(&app);
    app.db.set("bot_username", "kanki_test_bot");
    let u = app
        .db
        .create_user("tm1", 10.0, 30, 1, "wg", "", "", 0)
        .unwrap();
    let other = app
        .db
        .create_user("tm2", 10.0, 30, 1, "wg", "", "", 0)
        .unwrap();
    let pid = listed_plans(&app)[1].id;
    let mine = "a1b2c3d4e5f6a7b8-MINE-0001";
    let (st, v, _) = call(
        &app,
        Method::POST,
        "/api/app/toman-intent",
        "198.51.100.93",
        Some(&format!(r#"{{"plan_id":{},"device_id":"{}"}}"#, pid, mine)),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{}", v);
    let tok = v["intent_token"].as_str().unwrap().to_string();
    // the device id is never kept as sent: only its keyed hash, not the trial's hash of the same device
    let dev: String = app.db.with(|c| {
        c.query_row("SELECT dev FROM app_intents WHERE token=?1", [&tok], |r| {
            r.get(0)
        })
        .unwrap()
    });
    assert_eq!(dev.len(), 64);
    assert!(
        !dev.contains("mine") && Some(dev.clone()) != device_hash(&device_key(&app).unwrap(), mine)
    );
    let ask = |t: &str, d: &str| format!(r#"{{"token":"{}","device_id":"{}"}}"#, t, d);
    let st_of = |v: &Value| v["status"].as_str().map(|s| s.to_string());
    let (st, v, h) = call(
        &app,
        Method::POST,
        "/api/app/toman-intent/status",
        "198.51.100.93",
        Some(&ask(&tok, mine)),
        None,
    )
    .await;
    assert_eq!(
        (st, st_of(&v).as_deref(), v["renewal"].as_bool()),
        (StatusCode::OK, Some("pending"), Some(false)),
        "{}",
        v
    );
    assert!(v.get("activation_code").is_none());
    assert_eq!(h["cache-control"], "no-store");
    // the bot takes it, the receipt makes an order (with the admin): still pending, still no code
    assert!(take_intent(&app, &tok).is_some());
    app.db.exec("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created,src) VALUES(1,1,'new',0,'card','1','pending','','',?1,'app')", &[&now()]).unwrap();
    let oid: i64 = app.db.with(|c| {
        c.query_row("SELECT MAX(id) FROM orders", [], |r| r.get(0))
            .unwrap()
    });
    intent_order(&app, &tok, oid);
    let status = |d: &str| {
        let (a, t) = (app.clone(), tok.clone());
        let d = d.to_string();
        async move {
            call(
                &a,
                Method::POST,
                "/api/app/toman-intent/status",
                "198.51.100.93",
                Some(&ask(&t, &d)),
                None,
            )
            .await
        }
    };
    assert_eq!(st_of(&status(mine).await.1).as_deref(), Some("pending"));
    // done but the account not saved yet: pending (never another account's code)
    app.db
        .exec("UPDATE orders SET status='done' WHERE id=?1", &[&oid])
        .unwrap();
    let v = status(mine).await.1;
    assert_eq!(st_of(&v).as_deref(), Some("pending"));
    assert!(v.get("activation_code").is_none());
    intent_delivered(&app, oid, u.id);
    let v = status(mine).await.1;
    assert_eq!(
        (st_of(&v).as_deref(), v["activation_code"].as_str()),
        (Some("paid"), Some(u.sub_code().as_str())),
        "{}",
        v
    );
    assert_ne!(
        v["activation_code"].as_str(),
        Some(other.sub_code().as_str())
    );
    // anyone else who has the token (it is in the Telegram link): nothing, not even whether it exists
    for thief in [
        "ffffffffffffffff-OTHER-0001",
        "A1B2C3D4E5F6A7B8-MINE-0002",
        "a1b2c3d4e5f6a7b8-mine-000",
    ] {
        let (st, v, _) = status(thief).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{}: {}", thief, v);
        assert!(!v.to_string().contains("kanki-"), "{}", v);
    }
    // the same device written in capitals is the same device
    assert_eq!(
        st_of(&status("A1B2C3D4E5F6A7B8-MINE-0001").await.1).as_deref(),
        Some("paid")
    );
    // a token made before 3.84.1 (no device kept): it belongs to no device
    let old = "OoLlDdTtOoKkEeNnXxXxXx";
    app.db.exec("INSERT INTO app_intents(token,plan_id,target,created,exp,used,oid,uid) VALUES(?1,1,0,?2,?3,1,?4,?5)", &[&old, &now(), &(now() + 1800), &oid, &u.id]).unwrap();
    assert_eq!(
        call(
            &app,
            Method::POST,
            "/api/app/toman-intent/status",
            "198.51.100.93",
            Some(&ask(old, mine)),
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    // rejected
    app.db
        .exec("UPDATE orders SET status='rejected' WHERE id=?1", &[&oid])
        .unwrap();
    assert_eq!(st_of(&status(mine).await.1).as_deref(), Some("rejected"));
    // malformed: a bad token, a bad device, extra or missing fields, or the old GET form
    for (body, want) in [
        (ask("x", mine), StatusCode::NOT_FOUND),
        (ask("ZZZZZZZZZZZZZZZZZZZZZZ", mine), StatusCode::NOT_FOUND),
        (ask(&tok, "<script>"), StatusCode::NOT_FOUND),
        (format!(r#"{{"token":"{}"}}"#, tok), StatusCode::BAD_REQUEST),
        (
            format!(
                r#"{{"token":"{}","device_id":"{}","code":"kanki-1-abcd"}}"#,
                tok, mine
            ),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        assert_eq!(
            call(
                &app,
                Method::POST,
                "/api/app/toman-intent/status",
                "198.51.100.93",
                Some(&body),
                None
            )
            .await
            .0,
            want,
            "{}",
            body
        );
    }
    assert_ne!(
        call(
            &app,
            Method::GET,
            &format!("/api/app/toman-intent/{}/status", tok),
            "198.51.100.93",
            None,
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &app,
            Method::GET,
            "/app/return?t=abc",
            "198.51.100.93",
            None,
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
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
/// Strict input; sales closed, an unknown plan and a dead discount code are refused.
#[tokio::test]
async fn a_quote_prices_like_an_order_and_changes_nothing() {
    let app = crate::test_app();
    shop(&app);
    ton_on(&app);
    let pid = listed_plans(&app)[1].id;
    app.db
        .exec(
            "INSERT INTO discounts(code,percent,uses_left) VALUES('OFF10',10,1)",
            &[],
        )
        .unwrap();
    let orders = || {
        app.db.with(|c| {
            c.query_row("SELECT COUNT(*) FROM app_orders", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
        })
    };
    let uses = || {
        app.db.with(|c| {
            c.query_row(
                "SELECT uses_left FROM discounts WHERE code='OFF10'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
        })
    };
    let q = |b: String| {
        let app = app.clone();
        async move {
            call(
                &app,
                Method::POST,
                "/api/app/quote",
                "198.51.100.90",
                Some(&b),
                None,
            )
            .await
        }
    };
    for _ in 0..3 {
        let (st, v, h) = q(format!(r#"{{"plan_id":{},"discount_code":"OFF10"}}"#, pid)).await;
        assert_eq!(st, StatusCode::OK, "{}", v);
        assert_eq!(h["cache-control"], "no-store");
        assert_eq!(
            (v["discount_pct"].as_i64(), v["ton_enabled"].as_bool()),
            (Some(10), Some(true)),
            "{}",
            v
        );
    }
    assert_eq!((orders(), uses()), (0, 1), "a quote is read-only");
    // the same numbers as the order made right after
    let (_, quote, _) = q(format!(r#"{{"plan_id":{},"discount_code":"OFF10"}}"#, pid)).await;
    let (st, order, _) = call(&app, Method::POST, "/api/app/orders", "198.51.100.91", Some(&format!(r#"{{"device_id":"order-device-000001","plan_id":{},"new_account":true,"discount_code":"OFF10"}}"#, pid)), None).await;
    assert_eq!(st, StatusCode::OK, "{}", order);
    for k in [
        "amount_toman",
        "usd_amount",
        "usd_toman_rate",
        "ton_usd_rate",
    ] {
        assert_eq!(quote[k], order[k], "{}", k);
    }
    assert_eq!(quote["ton_amount"], order["ton_amount"]);
    assert_eq!(
        (
            quote["amount_toman"].as_i64(),
            quote["usd_toman_rate"].as_i64()
        ),
        (
            Some(discounted(listed_plans(&app)[1].toman, 10)),
            Some(100000)
        )
    );
    // refused: unknown fields, no plan, a plan not on sale, a dead code, sales closed, no rate
    for (b, want) in [
        (
            format!(r#"{{"plan_id":{},"toman":1}}"#, pid),
            StatusCode::BAD_REQUEST,
        ),
        ("{}".to_string(), StatusCode::BAD_REQUEST),
        (r#"{"plan_id":999999}"#.to_string(), StatusCode::NOT_FOUND),
        (
            format!(r#"{{"plan_id":{},"discount_code":"NOPE"}}"#, pid),
            StatusCode::BAD_REQUEST,
        ),
        ("not json".to_string(), StatusCode::BAD_REQUEST),
    ] {
        assert_eq!(q(b.clone()).await.0, want, "{}", b);
    }
    app.db.set("sales_on", "0");
    assert_eq!(
        q(format!(r#"{{"plan_id":{}}}"#, pid)).await.0,
        StatusCode::FORBIDDEN
    );
}

/// 3.82.3: the app trial's first-purchase offer. A device that claimed the trial gets 15 % on every listed plan from
/// the claim to 24 hours after the trial ends; a device that never claimed one (or an id made up) gets nothing. The
/// quote, the TON order and the toman handover all price with it, never stacked with a code: the better of the two,
/// and the code is spent only when it is the one used. The window, the percent and «off» are the admin's.
#[tokio::test]
async fn the_trial_offer_is_the_devices_own_and_priced_here() {
    let app = crate::test_app();
    shop(&app);
    ton_on(&app);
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
    // the quote and the order price with it; a weaker code is not spent, a stronger one is used instead
    app.db
        .exec(
            "INSERT INTO discounts(code,percent,uses_left) VALUES('OFF10',10,1),('OFF20',20,1)",
            &[],
        )
        .unwrap();
    let pid = plans[1].id;
    let q = |extra: &str| {
        let app = app.clone();
        let b = format!(r#"{{"plan_id":{},"device_id":"{}"{}}}"#, pid, dev, extra);
        async move {
            call(
                &app,
                Method::POST,
                "/api/app/quote",
                "198.51.100.32",
                Some(&b),
                None,
            )
            .await
            .1
        }
    };
    assert_eq!(
        (
            q("").await["amount_toman"].as_i64(),
            q("").await["discount_pct"].as_i64()
        ),
        (Some(discounted(plans[1].toman, 15)), Some(15))
    );
    assert_eq!(
        q(r#","discount_code":"OFF10""#).await["discount_pct"].as_i64(),
        Some(15)
    );
    assert_eq!(
        q(r#","discount_code":"OFF20""#).await["discount_pct"].as_i64(),
        Some(20)
    );
    let (st, o, _) = call(
        &app,
        Method::POST,
        "/api/app/orders",
        "198.51.100.33",
        Some(&format!(
            r#"{{"plan_id":{},"new_account":true,"device_id":"{}","discount_code":"OFF10"}}"#,
            pid, dev
        )),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{}", o);
    assert_eq!(
        o["amount_toman"].as_i64(),
        Some(discounted(plans[1].toman, 15))
    );
    let disc: String = app.db.with(|c| {
        c.query_row(
            "SELECT discount FROM app_orders ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(
        disc, "",
        "the weaker code is not the one used, so it is not spent"
    );
    let (_, o, _) = call(
        &app,
        Method::POST,
        "/api/app/orders",
        "198.51.100.33",
        Some(&format!(
            r#"{{"plan_id":{},"new_account":true,"device_id":"{}","discount_code":"OFF20"}}"#,
            pid, dev
        )),
        None,
    )
    .await;
    assert_eq!(
        o["amount_toman"].as_i64(),
        Some(discounted(plans[1].toman, 20))
    );
    // a made-up device id prices at the full price
    let (_, o, _) = call(
        &app,
        Method::POST,
        "/api/app/orders",
        "198.51.100.33",
        Some(&format!(
            r#"{{"plan_id":{},"new_account":true,"device_id":"ffffffffffffffff-OTHER-1"}}"#,
            pid
        )),
        None,
    )
    .await;
    assert_eq!(o["amount_toman"].as_i64(), Some(plans[1].toman));
    // the toman handover carries the percent to the bot (and none for another device)
    app.db.set("bot_username", "KankiBot");
    let (st, v, _) = call(
        &app,
        Method::POST,
        "/api/app/toman-intent",
        "198.51.100.34",
        Some(&format!(r#"{{"plan_id":{},"device_id":"{}"}}"#, pid, dev)),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{}", v);
    assert_eq!(
        take_intent(&app, v["intent_token"].as_str().unwrap()).map(|x| x.2),
        Some(15)
    );
    let (_, v, _) = call(
        &app,
        Method::POST,
        "/api/app/toman-intent",
        "198.51.100.34",
        Some(&format!(
            r#"{{"plan_id":{},"device_id":"ffffffffffffffff-OTHER-1"}}"#,
            pid
        )),
        None,
    )
    .await;
    assert_eq!(
        take_intent(&app, v["intent_token"].as_str().unwrap()).map(|x| x.2),
        Some(0)
    );
    // the admin's switch and window: 0 % = off; 24 h after the trial's end it is over
    app.db.set("app_offer_pct", "0");
    assert_eq!(offer(dev).await.1["pct"].as_i64(), Some(0));
    assert_eq!(q("").await["discount_pct"].as_i64(), Some(0));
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

/// 3.85: a TON order holds its discount code's use from the moment it is made: two orders cannot both take the last
/// use, and an order dropped unpaid gives it back. A paid order does not spend it a second time.
#[tokio::test]
async fn an_order_holds_the_last_discount_use_and_gives_it_back_unpaid() {
    let app = crate::test_app();
    shop(&app);
    ton_on(&app);
    let pid = listed_plans(&app)[0].id;
    app.db
        .exec(
            "INSERT INTO discounts(code,percent,uses_left) VALUES('LAST1',30,1)",
            &[],
        )
        .unwrap();
    let uses = || {
        app.db.with(|c| {
            c.query_row(
                "SELECT uses_left FROM discounts WHERE code='LAST1'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
        })
    };
    let body = format!(
        r#"{{"device_id":"order-device-000001","plan_id":{},"new_account":true,"discount_code":"LAST1"}}"#,
        pid
    );
    let (a, b) = tokio::join!(
        call(
            &app,
            Method::POST,
            "/api/app/orders",
            "198.51.100.110",
            Some(&body),
            None
        ),
        call(
            &app,
            Method::POST,
            "/api/app/orders",
            "198.51.100.111",
            Some(&body),
            None
        )
    );
    let mut codes = [a.0, b.0];
    codes.sort();
    assert_eq!(
        codes,
        [StatusCode::OK, StatusCode::BAD_REQUEST],
        "{} {}",
        a.1,
        b.1
    );
    assert_eq!(uses(), 0);
    // paid: the use stays spent once (not twice)
    let o = pending_orders(&app).into_iter().next().unwrap();
    assert_eq!(o.discount, "LAST1");
    settle(
        &app,
        &o,
        &tx("bGFzdDE=", o.ton_nano, &o.memo, now(), WALLET),
    )
    .unwrap()
    .unwrap();
    assert_eq!(uses(), 0);
    // another order with a fresh use, left unpaid past its time: the sweep gives the use back
    app.db
        .exec("UPDATE discounts SET uses_left=1 WHERE code='LAST1'", &[])
        .unwrap();
    assert_eq!(
        call(
            &app,
            Method::POST,
            "/api/app/orders",
            "198.51.100.112",
            Some(&body),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(uses(), 0);
    app.db
        .exec(
            "UPDATE app_orders SET created=?1 WHERE status='pending'",
            &[&(now() - UNPAID_TTL - 60)],
        )
        .unwrap();
    assert_eq!(sweep(&app, now()), 1);
    assert_eq!(uses(), 1);
}

/// 3.85: the trial's first-purchase offer is one purchase: spent when the order that used it is paid
#[tokio::test]
async fn the_trial_offer_is_spent_by_the_purchase_that_used_it() {
    let app = crate::test_app();
    shop(&app);
    ton_on(&app);
    let dev = "spend-offer-device-01";
    assert_eq!(
        call(
            &app,
            Method::POST,
            "/api/app/trial",
            "198.51.100.120",
            Some(&format!(r#"{{"device_id":"{}"}}"#, dev)),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    let pid = listed_plans(&app)[0].id;
    let order = format!(
        r#"{{"device_id":"{}","plan_id":{},"new_account":true}}"#,
        dev, pid
    );
    let (st, a, _) = call(
        &app,
        Method::POST,
        "/api/app/orders",
        "198.51.100.121",
        Some(&order),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{}", a);
    assert_eq!(
        a["amount_toman"].as_i64(),
        Some(discounted(listed_plans(&app)[0].toman, 15))
    );
    // not spent while unpaid
    assert_eq!(device_offer(&app, Some(dev)).map(|x| x.0), Some(15));
    let o = pending_orders(&app).into_iter().next().unwrap();
    assert!(!o.offer_dev.is_empty());
    settle(
        &app,
        &o,
        &tx("b2ZmZXI=", o.ton_nano, &o.memo, now(), WALLET),
    )
    .unwrap()
    .unwrap();
    assert_eq!(device_offer(&app, Some(dev)), None);
    let (_, b, _) = call(
        &app,
        Method::POST,
        "/api/app/orders",
        "198.51.100.121",
        Some(&order),
        None,
    )
    .await;
    assert_eq!(
        b["amount_toman"].as_i64(),
        Some(listed_plans(&app)[0].toman)
    );
}

/// 3.85: a finished trial is kept while an app order or handover may still renew it; a custom quote writes nothing
#[tokio::test]
async fn a_trial_with_an_open_app_purchase_stays_and_a_custom_quote_writes_nothing() {
    let app = crate::test_app();
    shop(&app);
    ton_on(&app);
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
    app.db.exec("INSERT INTO app_orders(public_id,plan_id,target,toman,ton_nano,memo,wallet,status,created) VALUES('O1',1,?1,1,'1','M9','0:A','pending',?2)", &[&t.id, &now()]).unwrap();
    assert!(
        app.db.finished_trials().is_empty(),
        "a TON order renewing it is still waiting"
    );
    app.db
        .exec("UPDATE app_orders SET status='paid'", &[])
        .unwrap();
    app.db.exec("INSERT INTO app_intents(token,plan_id,target,created,exp) VALUES('TTTTTTTTTTTTTTTTTTTTTT',1,?1,?2,?3)", &[&t.id, &now(), &(now() + 600)]).unwrap();
    assert!(
        app.db.finished_trials().is_empty(),
        "a toman handover renewing it is still open"
    );
    app.db
        .exec("UPDATE app_intents SET exp=?1", &[&(now() - 1)])
        .unwrap();
    assert_eq!(app.db.finished_trials().len(), 1);
    // a custom size is priced in memory: no plan row
    if crate::shop::custom_on(&app.db) {
        let plans = || {
            app.db.with(|c| {
                c.query_row("SELECT COUNT(*) FROM plans", [], |r| r.get::<_, i64>(0))
                    .unwrap()
            })
        };
        let before = plans();
        let p = crate::shop::pricing(&app.db);
        let b = format!(r#"{{"gb":{},"days":{}}}"#, p.min_gb, p.min_days);
        let (st, v, _) = call(
            &app,
            Method::POST,
            "/api/app/quote",
            "198.51.100.130",
            Some(&b),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{}", v);
        assert_eq!(plans(), before);
    }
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
