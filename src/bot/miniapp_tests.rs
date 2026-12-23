//! The mini app's server side: who is asking, one-time changes, ownership of every account, the tiers, the backup's ticket
use super::*;

/// «اشتراک من» gets only what the account's tier delivers: V2Ray the link (no code); آمنزیا و وایرگارد the backup and the
/// configs page (no V2Ray link, no code); Kanki VPN the code (no link); an account from before the tiers keeps what it had
#[test]
fn my_subscription_cards_get_only_their_tier() {
    let app = crate::test_app();
    let info = r#"{"awg_pub":"YXdncHViYXdncHViYXdncHViYXdncHViYXdncHViYXc=","awg_port":"51821","hy2_port":"8443"}"#;
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online) VALUES('de','DE','https://x','198.51.100.8','t','custom',?1,1)", &[&info]).unwrap();
    let mk = |name: &str, svc: &str| {
        let u = app
            .db
            .create_user(name, 10.0, 30, 1, &app.db.service_protocols(svc), "", "", 0)
            .unwrap();
        app.db
            .exec("UPDATE users SET tier=?1 WHERE id=?2", &[&svc, &u.id])
            .unwrap();
        app.db.user(u.id).unwrap()
    };
    let (b, p, v) = (mk("bas", "basic"), mk("pro", "pro"), mk("vip", "vip"));
    let j = |u: &User| account_json(&app, u);
    let (jb, jp, jv) = (j(&b), j(&p), j(&v));
    // (link, code, backup, WireGuard files)
    let has = |x: &Value| {
        (
            x["v2link"] != "",
            x["code"] != "",
            x["amz"] == true,
            x["awg"] == true,
        )
    };
    assert_eq!(has(&jb), (true, false, false, false), "{}", jb);
    assert_eq!(has(&jp), (false, false, true, true), "{}", jp);
    assert_eq!(has(&jv), (false, true, false, false), "{}", jv);
    assert_eq!(jv["code"], v.sub_code().as_str());
    // a link on the page is the hashed one, never the code
    for (x, u) in [(&jb, &b), (&jp, &p), (&jv, &v)] {
        let page = x["page"].as_str().unwrap();
        assert!(
            page.contains("/sub/h/") && !page.contains(&u.sub_code()),
            "{}",
            page
        );
    }
    assert_eq!(
        (&jb["tier"], &jp["tier"], &jv["tier"]),
        (&json!("basic"), &json!("pro"), &json!("vip"))
    );
    app.db
        .exec(
            "UPDATE users SET protocols='xray,hy2,awg,wg', strict=0 WHERE id=?1",
            &[&p.id],
        )
        .unwrap();
    let old = j(&app.db.user(p.id).unwrap());
    assert_eq!(has(&old), (true, false, true, true), "{}", old);
}

/// 3.82: «اشتراک من» gets only what the account's tier delivers: V2Ray the link (no code); آمنزیا و وایرگارد the

#[tokio::test]
async fn the_page_goes_gzipped_with_an_etag_and_an_unchanged_one_is_not_sent_again() {
    let mut h = HeaderMap::new();
    h.insert(
        header::ACCEPT_ENCODING,
        "gzip, deflate, br".parse().unwrap(),
    );
    let r = page(h.clone()).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.headers()[header::CONTENT_ENCODING], "gzip");
    assert_eq!(r.headers()[header::CACHE_CONTROL], "no-cache");
    let tag = r.headers()[header::ETAG].to_str().unwrap().to_string();
    let body = axum::body::to_bytes(r.into_body(), 1 << 22).await.unwrap();
    let mut plain = String::new();
    std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(&body[..]), &mut plain)
        .unwrap();
    assert!(
        plain.starts_with("<!doctype html>") && plain.len() > body.len() * 2,
        "{} → {}",
        plain.len(),
        body.len()
    );
    // the same tag again: 304 and no body
    h.insert(header::IF_NONE_MATCH, tag.parse().unwrap());
    let r = page(h.clone()).await;
    assert_eq!(r.status(), StatusCode::NOT_MODIFIED);
    assert!(axum::body::to_bytes(r.into_body(), 1024)
        .await
        .unwrap()
        .is_empty());
    // another tag (an older page) and no gzip: the whole page, plain
    let mut h = HeaderMap::new();
    h.insert(header::IF_NONE_MATCH, "\"0000\"".parse().unwrap());
    let r = page(h).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(r.headers().get(header::CONTENT_ENCODING).is_none());
}

/// init data signed the way Telegram signs it
fn signed(token: &str, fields: &[(&str, &str)]) -> String {
    let mut f: Vec<(String, String)> = fields
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    f.sort();
    let check = f
        .iter()
        .map(|(k, v)| format!("{}={}", k, v))
        .collect::<Vec<_>>()
        .join("\n");
    let mut m = Hmac::<Sha256>::new_from_slice(b"WebAppData").unwrap();
    m.update(token.as_bytes());
    let secret = m.finalize().into_bytes();
    let mut m = Hmac::<Sha256>::new_from_slice(&secret).unwrap();
    m.update(check.as_bytes());
    let hash = hex::encode(m.finalize().into_bytes());
    let enc = |s: &str| {
        s.bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{:02X}", b)
                }
            })
            .collect::<String>()
    };
    let mut out: Vec<String> = fields
        .iter()
        .map(|(k, v)| format!("{}={}", k, enc(v)))
        .collect();
    out.push(format!("hash={}", hash));
    out.join("&")
}

#[test]
fn only_init_data_signed_with_this_bot_token_names_a_customer() {
    let tok = "123456:ABC-test";
    let user = r#"{"id":777000111,"first_name":"علی","username":"ali_k"}"#;
    let init = signed(
        tok,
        &[
            ("query_id", "AAH"),
            ("user", user),
            ("auth_date", "1000000"),
        ],
    );
    assert_eq!(verify(tok, &init, 1000100, INIT_MAX_AGE), Some(777000111));
    // another bot's token, a changed user, an old one, nothing
    assert_eq!(verify("999:other", &init, 1000100, INIT_MAX_AGE), None);
    assert_eq!(
        verify(
            tok,
            &init.replace("777000111", "777000112"),
            1000100,
            INIT_MAX_AGE
        ),
        None
    );
    assert_eq!(
        verify(tok, &init, 1000000 + INIT_MAX_AGE + 1, INIT_MAX_AGE),
        None
    );
    assert_eq!(verify(tok, "", 1000100, INIT_MAX_AGE), None);
    assert_eq!(verify("", &init, 1000100, INIT_MAX_AGE), None);
    assert_eq!(
        verify(
            tok,
            &init.replace("&hash=", "&hash=00"),
            1000100,
            INIT_MAX_AGE
        ),
        None
    );
}

#[test]
fn the_mini_app_opens_on_the_panel_domain_even_with_the_iran_relay_on() {
    let app = crate::test_app_env(&[("DOMAIN", "panel.example.com")]);
    app.db.set(
        "sub_iran",
        r#"{"server":"ir1","domain":"sub.iran.example","port":2053,"ready":true}"#,
    );
    // the subscription links still go through the Iran relay, the mini app does not
    assert_eq!(
        crate::api::sub_origin(&app),
        "https://sub.iran.example:2053"
    );
    assert_eq!(url(&app), "https://panel.example.com/tg/");
    app.db.set("sub_domain", "sub.example.com");
    assert_eq!(url(&app), "https://sub.example.com/tg/");
}

/// A Hysteria2 link every V2Box / v2rayNG reads: the password, host:port, a slash, no empty "?", the name; the page's own
/// link is the hashed one
#[test]
fn a_link_is_one_the_apps_read() {
    let app = crate::test_app_env(&[("DOMAIN", "panel.example.com")]);
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,info,online) VALUES('local','GERMANY','','','',?1,1)", &[&json!({"hy2_port": "8443"}).to_string()]).unwrap();
    let mk = |name: &str, protocols: &str| {
        app.db
            .create_user(name, 10.0, 30, 1, protocols, "", "", 0)
            .unwrap()
    };
    let u = mk("mahtab87", "hy2");
    let want = format!(
        "hysteria2://{}@panel.example.com:8443/#{}",
        crate::creds::hy2_pass(&u),
        crate::util::pct("GERMANY · 1")
    );
    assert_eq!(crate::api::v2_links(&app, &u), [want]);
    let page = crate::api::account_link(&app, &u);
    assert_eq!(
        page,
        format!(
            "https://panel.example.com/sub/h/{}",
            crate::sublink::hash_of(&app, &u)
        )
    );
    assert!(!page.contains(&u.code));
    // a WireGuard-only account has no such link
    assert!(crate::api::v2_links(&app, &mk("sara12", "wg")).is_empty());
}

/// One request to the mini app's API: (status, JSON)
async fn hit(
    app: &Arc<App>,
    m: &str,
    uri: &str,
    init: Option<&str>,
    nonce: Option<&str>,
    body: Option<Value>,
) -> (u16, Value) {
    use tower::ServiceExt;
    let mut r = axum::http::Request::builder().method(m).uri(uri);
    if let Some(i) = init {
        r = r.header("x-tg-init", i);
    }
    if let Some(n) = nonce {
        r = r.header("x-tg-nonce", n);
    }
    if body.is_some() {
        r = r.header("content-type", "application/json");
    }
    let r = r
        .body(axum::body::Body::from(
            body.map(|b| b.to_string()).unwrap_or_default(),
        ))
        .unwrap();
    let res = crate::api::master_router(app.clone())
        .oneshot(r)
        .await
        .unwrap();
    let st = res.status().as_u16();
    let v: Value = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap_or(Value::Null);
    (st, v)
}

/// Configs only for a working account and only what its tier delivers; a page link never carries the code
#[tokio::test]
async fn configs_follow_the_accounts_state_and_tier() {
    let app = crate::test_app();
    let tok = "123456:SALES-test";
    app.db.set("bot_token", tok);
    app.db.set("bot_admins", "500");
    let init = |id: i64| {
        signed(
            tok,
            &[
                ("user", &format!(r#"{{"id":{}}}"#, id)),
                ("auth_date", &now().to_string()),
            ],
        )
    };
    let me = init(700);
    // a V2Ray (basic) account: no WireGuard files, no AmneziaVPN backup
    let basic = app
        .db
        .create_user("basic1", 10.0, 30, 1, "xray", "", "order #1", 700)
        .unwrap();
    app.db
        .exec(
            "UPDATE users SET tier='basic', strict=1 WHERE id=?1",
            &[&basic.id],
        )
        .unwrap();
    let n = || crate::util::rand_token(24);
    for what in ["amz:i", "cfg:w", "cfg:a:TR"] {
        let (st, v) = hit(
            &app,
            "POST",
            "/tg/api/send",
            Some(&me),
            Some(&n()),
            Some(json!({"uid": basic.id, "what": what})),
        )
        .await;
        assert_eq!(st, 403, "{} {}", what, v);
    }
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/file",
            Some(&me),
            Some(&n()),
            Some(json!({"uid": basic.id, "p": "i"}))
        )
        .await
        .0,
        403
    );
    // a pro account that ran out: nothing either
    let pro = app
        .db
        .create_user("pro1", 10.0, 30, 1, "wg,awg", "", "order #2", 700)
        .unwrap();
    app.db
        .exec(
            "UPDATE users SET tier='pro', strict=1, expires_at=?1 WHERE id=?2",
            &[&(now() - 10), &pro.id],
        )
        .unwrap();
    for what in ["amz:i", "cfg:w"] {
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/send",
                Some(&me),
                Some(&n()),
                Some(json!({"uid": pro.id, "what": what}))
            )
            .await
            .0,
            403,
            "{}",
            what
        );
    }
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/file",
            Some(&me),
            Some(&n()),
            Some(json!({"uid": pro.id, "p": "i"}))
        )
        .await
        .0,
        403
    );
    // the page's links are the hashed form
    let (_, v) = hit(&app, "GET", "/tg/api/me", Some(&me), None, None).await;
    for a in v["accounts"].as_array().unwrap() {
        assert!(a["page"].as_str().unwrap().contains("/sub/h/"), "{}", a);
    }
}

/// 3.70: changes are POSTs with a one-time nonce, the init data only in the header, the report bot's init data
/// names no customer, and nobody reaches another customer's account
#[tokio::test]
async fn changes_are_one_time_posts_from_the_sales_bot_only() {
    let app = crate::test_app();
    let (sales, report) = ("123456:SALES-test", "654321:REPORT-test");
    app.db.set("bot_token", sales);
    app.db.set("mon_token", report);
    app.db.set("bot_admins", "500");
    app.db.set("mon_admins", "600");
    app.db.set("sales_on", "1");
    let mine = app
        .db
        .create_user("owner1", 10.0, 30, 1, "wg,awg", "", "order #1", 700)
        .unwrap();
    let theirs = app
        .db
        .create_user("other1", 10.0, 30, 1, "wg,awg", "", "order #2", 701)
        .unwrap();
    let init = |tok: &str, id: i64| {
        signed(
            tok,
            &[
                ("user", &format!(r#"{{"id":{}}}"#, id)),
                ("auth_date", &now().to_string()),
            ],
        )
    };
    let me = init(sales, 700);
    // no init data, or init data in the URL (old style): not a customer
    assert_eq!(
        hit(&app, "GET", "/tg/api/me", None, None, None).await.0,
        401
    );
    assert_eq!(
        hit(
            &app,
            "GET",
            &format!("/tg/api/me?init={}", pct_enc(&me)),
            None,
            None,
            None
        )
        .await
        .0,
        401
    );
    assert_eq!(
        hit(&app, "GET", "/tg/api/me", Some(&me), None, None)
            .await
            .0,
        200
    );
    // the report bot's init data never names a customer, even for the same Telegram id
    assert_eq!(
        hit(
            &app,
            "GET",
            "/tg/api/me",
            Some(&init(report, 700)),
            None,
            None
        )
        .await
        .0,
        401
    );
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/send",
            Some(&init(report, 700)),
            Some("n0000000000000000001"),
            Some(json!({"uid": mine.id, "what": "cfg:w"}))
        )
        .await
        .0,
        401
    );
    // an old init data (over an hour) is refused
    let old = signed(
        sales,
        &[
            ("user", r#"{"id":700}"#),
            ("auth_date", &(now() - INIT_MAX_AGE - 5).to_string()),
        ],
    );
    assert_eq!(
        hit(&app, "GET", "/tg/api/me", Some(&old), None, None)
            .await
            .0,
        401
    );
    // the changing routes are POST only
    for p in [
        "/tg/api/buy",
        "/tg/api/trial",
        "/tg/api/send",
        "/tg/api/upgrade",
    ] {
        assert_eq!(
            hit(
                &app,
                "GET",
                &format!("{}?uid={}&what=cfg:w&pid=1", p, mine.id),
                Some(&me),
                None,
                None
            )
            .await
            .0,
            405,
            "{}",
            p
        );
    }
    // without a nonce, with a bad one, and the same one twice
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/send",
            Some(&me),
            None,
            Some(json!({"uid": mine.id, "what": "zz"}))
        )
        .await
        .0,
        400
    );
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/send",
            Some(&me),
            Some("short"),
            Some(json!({"uid": mine.id, "what": "zz"}))
        )
        .await
        .0,
        400
    );
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/send",
            Some(&me),
            Some("nonce-aaaaaaaaaaaa-1"),
            Some(json!({"uid": mine.id, "what": "zz"}))
        )
        .await
        .0,
        400
    );
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/send",
            Some(&me),
            Some("nonce-aaaaaaaaaaaa-1"),
            Some(json!({"uid": mine.id, "what": "zz"}))
        )
        .await
        .0,
        409
    );
    // another customer's account: «not found» on every route (IDOR)
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/send",
            Some(&me),
            Some("nonce-aaaaaaaaaaaa-2"),
            Some(json!({"uid": theirs.id, "what": "cfg:w"}))
        )
        .await
        .0,
        404
    );
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/file",
            Some(&me),
            Some("nonce-aaaaaaaaaaaa-3"),
            Some(json!({"uid": theirs.id, "p": "a"}))
        )
        .await
        .0,
        404
    );
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/upgrade",
            Some(&me),
            Some("nonce-aaaaaaaaaaaa-4"),
            Some(json!({"uid": theirs.id}))
        )
        .await
        .0,
        404
    );
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/buy",
            Some(&me),
            Some("nonce-aaaaaaaaaaaa-5"),
            Some(json!({"pid": 999999, "renew": theirs.id}))
        )
        .await
        .0,
        404
    );
    // 3.78: the upgrade never takes a price from the page, and offers only higher tiers' plans
    crate::shop::curated_once(&app.db);
    let basic = app
        .db
        .create_user("basic1", 30.0, 20, 1, "xray,hy2", "", "", 700)
        .unwrap();
    let plan = |svc: &str| -> i64 {
        app.db.with(|c| {
            c.query_row(
                "SELECT id FROM plans WHERE active=1 AND service=?1 ORDER BY toman DESC LIMIT 1",
                [svc],
                |r| r.get(0),
            )
            .unwrap()
        })
    };
    for (i, k) in ["price", "payable", "credit", "toman"].iter().enumerate() {
        let mut b = json!({"uid": basic.id, "plan": plan("vip")});
        b[*k] = json!(1000);
        assert_eq!(
            hit(
                &app,
                "POST",
                "/tg/api/upgrade",
                Some(&me),
                Some(&format!("nonce-upg-aaaaaaaa-{}", i)),
                Some(b)
            )
            .await
            .0,
            400,
            "{}",
            k
        );
    }
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/upgrade",
            Some(&me),
            Some("nonce-upg-bbbbbbbb-1"),
            Some(json!({"uid": basic.id, "plan": plan("basic")}))
        )
        .await
        .0,
        409
    );
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/upgrade",
            Some(&me),
            Some("nonce-upg-bbbbbbbb-2"),
            Some(json!({"uid": theirs.id, "plan": plan("vip")}))
        )
        .await
        .0,
        404
    );
    assert_eq!(
        app.db.with(|c| c
            .query_row(
                "SELECT COUNT(*) FROM plans WHERE category LIKE 'upgrade:%'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap()),
        0
    );
    // 3.85: a renewal stays in its account's tier (a listed or a custom plan of another tier is an upgrade)
    assert_eq!(basic.tier(), crate::access::Tier::Basic);
    let plans_before: i64 = app.db.with(|c| {
        c.query_row("SELECT COUNT(*) FROM plans", [], |r| r.get(0))
            .unwrap()
    });
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/buy",
            Some(&me),
            Some("nonce-rnw-aaaaaaaa-1"),
            Some(json!({"pid": plan("vip"), "renew": basic.id}))
        )
        .await
        .0,
        409
    );
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/buy",
            Some(&me),
            Some("nonce-rnw-aaaaaaaa-2"),
            Some(json!({"svc": "vip", "gb": 50, "days": 30, "users": 1, "renew": basic.id}))
        )
        .await
        .0,
        409
    );
    assert_eq!(
        app.db.with(|c| c
            .query_row("SELECT COUNT(*) FROM plans", [], |r| r.get::<_, i64>(0))
            .unwrap()),
        plans_before,
        "no custom plan is made for a refused renewal"
    );
    // the account's upgrades as the page sees them: the higher plans with the panel's own prices
    let (st, v) = hit(&app, "GET", "/tg/api/me", Some(&me), None, None).await;
    let acc = v["accounts"]
        .as_array()
        .or(v["list"].as_array())
        .and_then(|l| l.iter().find(|a| a["id"] == basic.id).cloned())
        .unwrap_or_else(|| panic!("{}", v));
    assert_eq!((st, acc["tier"].as_str()), (200, Some("basic")));
    let ups = acc["upgrade"]["plans"].as_array().unwrap();
    assert_eq!(ups.len(), 8);
    assert!(ups.iter().all(|q| q["tier"] != "basic"
        && q["payable"].as_i64()
            == Some(q["price"].as_i64().unwrap() - q["credit"].as_i64().unwrap())));
    // a body that is not an object, or too big
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/send",
            Some(&me),
            Some("nonce-aaaaaaaaaaaa-6"),
            Some(json!([1, 2]))
        )
        .await
        .0,
        400
    );
    assert_eq!(
        hit(
            &app,
            "POST",
            "/tg/api/send",
            Some(&me),
            Some("nonce-aaaaaaaaaaaa-7"),
            Some(json!({"x": "y".repeat(20_000)}))
        )
        .await
        .0,
        413
    );
}

/// 3.70: the AmneziaVPN backup is fetched with a one-time ticket of the caller's own account
#[tokio::test]
async fn the_backup_download_is_a_one_time_ticket_of_ones_own_account() {
    let app = crate::test_app();
    let tok = "123456:SALES-test";
    app.db.set("bot_token", tok);
    let mine = app
        .db
        .create_user("owner2", 10.0, 30, 1, "wg,awg", "", "order #1", 710)
        .unwrap();
    let me = signed(
        tok,
        &[("user", r#"{"id":710}"#), ("auth_date", &now().to_string())],
    );
    // the old URL with the init data in it: refused
    assert_eq!(
        hit(
            &app,
            "GET",
            &format!("/tg/api/file?uid={}&p=a&init={}", mine.id, pct_enc(&me)),
            None,
            None,
            None
        )
        .await
        .0,
        401
    );
    let (st, v) = hit(
        &app,
        "POST",
        "/tg/api/file",
        Some(&me),
        Some("ticket-aaaaaaaaaaaa-1"),
        Some(json!({"uid": mine.id, "p": "a"})),
    )
    .await;
    assert_eq!(st, 200, "{}", v);
    let url = v["url"].as_str().unwrap().to_string();
    let t = url.split("t=").nth(1).unwrap().to_string();
    assert!(!url.contains(&mine.code) && t.len() >= 20);
    // the first use takes it (no config on this test panel: 404, but the ticket is used), the second is refused
    let first = hit(
        &app,
        "GET",
        &format!("/tg/api/file?t={}", t),
        None,
        None,
        None,
    )
    .await
    .0;
    assert!(first == 200 || first == 404, "{}", first);
    assert_eq!(
        hit(
            &app,
            "GET",
            &format!("/tg/api/file?t={}", t),
            None,
            None,
            None
        )
        .await
        .0,
        401
    );
    // a made-up or expired ticket
    assert_eq!(
        hit(
            &app,
            "GET",
            "/tg/api/file?t=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            None,
            None,
            None
        )
        .await
        .0,
        401
    );
    app.db.with(|c| c.execute("INSERT INTO tg_tickets(token,tg_id,uid,p,exp) VALUES('BBBBBBBBBBBBBBBBBBBBBBBB',710,?1,'a',?2)", rusqlite::params![mine.id, now() - 1])).unwrap();
    assert_eq!(
        hit(
            &app,
            "GET",
            "/tg/api/file?t=BBBBBBBBBBBBBBBBBBBBBBBB",
            None,
            None,
            None
        )
        .await
        .0,
        401
    );
    // a ticket of an account that changed hands meanwhile gives nothing
    let (_, v) = hit(
        &app,
        "POST",
        "/tg/api/file",
        Some(&me),
        Some("ticket-aaaaaaaaaaaa-2"),
        Some(json!({"uid": mine.id, "p": "a"})),
    )
    .await;
    let t = v["url"]
        .as_str()
        .unwrap()
        .split("t=")
        .nth(1)
        .unwrap()
        .to_string();
    app.db
        .exec("UPDATE users SET tg_id=999 WHERE id=?1", &[&mine.id])
        .unwrap();
    assert_eq!(
        hit(
            &app,
            "GET",
            &format!("/tg/api/file?t={}", t),
            None,
            None,
            None
        )
        .await
        .0,
        404
    );
}

fn pct_enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                (b as char).to_string()
            } else {
                format!("%{:02X}", b)
            }
        })
        .collect()
}
