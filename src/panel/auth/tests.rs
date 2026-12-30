use super::*;

#[test]
fn the_audit_chain_shows_a_changed_row() {
    let app = crate::test_app();
    for i in 0..5 {
        audit(
            &app,
            "admin",
            "POST",
            &format!("/api/users/{}", i),
            200,
            "203.0.113.1",
            "",
        );
    }
    assert_eq!(audit_broken(&app), Ok(None));
    let mid: i64 = app.db.with(|c| {
        c.query_row(
            "SELECT id FROM audit ORDER BY id LIMIT 1 OFFSET 2",
            [],
            |r| r.get(0),
        )
        .unwrap()
    });
    app.db
        .exec("UPDATE audit SET actor='someone-else' WHERE id=?1", &[&mid])
        .unwrap();
    assert_eq!(audit_broken(&app), Ok(Some(mid)));
}

/// 4.6.3: a deleted server is named nowhere in the history, neither by its id nor by the address it joined from. Who did
/// what stays, the chain is whole after it, and a row somebody changed by hand still shows
#[test]
fn a_deleted_server_leaves_the_history_and_the_chain_holds() {
    let app = crate::test_app();
    let row = |who: &str, path: &str, ip: &str| audit(&app, who, "POST", path, 200, ip, "");
    let me = "203.0.113.1";
    row("admin", "/api/servers", me);
    row("anonymous", "/join/register", "198.51.100.20");
    row("anonymous", "/join/register", "198.51.100.30");
    row("admin", "/api/servers/gone1234/update", me);
    row("admin", "/api/servers/node%3Anode-gone", me);
    row("admin", "/api/servers/live5678/update", me);
    row("admin", "/api/tunnels/agents/gone1234/join", me);
    row("admin", "/api/servers/fix-ports", me);
    row("admin", "/api/users/gone1234", me);
    let forget = || {
        app.db.with(|c| {
            forget_servers(
                c,
                |k| ["live5678", "local"].contains(&k),
                |ip| ip == "198.51.100.20",
            )
            .unwrap()
        })
    };
    assert_eq!(forget(), 4);
    assert_eq!(audit_broken(&app), Ok(None));
    let now: Vec<(String, String)> = app
        .db
        .rows("SELECT path,ip FROM audit ORDER BY id", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    let now: Vec<(&str, &str)> = now.iter().map(|x| (x.0.as_str(), x.1.as_str())).collect();
    assert_eq!(
        now,
        [
            ("/api/servers", me),
            ("/join/register", ""),
            ("/join/register", "198.51.100.30"),
            ("/api/servers/…/update", me),
            ("/api/servers/…", me),
            ("/api/servers/live5678/update", me),
            ("/api/tunnels/agents/…/join", me),
            ("/api/servers/fix-ports", me),
            ("/api/users/gone1234", me),
        ]
    );
    assert_eq!(forget(), 0);
    // a row changed by hand is not made good by the next deletion
    row("admin", "/api/servers/gone9999/update", me);
    row("admin", "/api/users/2", me);
    app.db
        .exec("UPDATE audit SET actor='someone-else' WHERE id=6", &[])
        .unwrap();
    assert_eq!(audit_broken(&app), Ok(Some(6)));
    assert_eq!(forget(), 1);
    assert_eq!(audit_broken(&app), Ok(Some(6)));
}

/// Refused calls of strangers are not written (a flood cannot evict the real audit rows); a signed-in change is
#[tokio::test]
async fn strangers_cannot_fill_the_audit() {
    use tower::ServiceExt;
    let app = crate::test_app();
    let count = || {
        app.db.with(|c| {
            c.query_row("SELECT COUNT(*) FROM audit", [], |r| r.get::<_, i64>(0))
                .unwrap()
        })
    };
    for _ in 0..20 {
        let r = Request::post("/api/users")
            .header("content-type", "application/json")
            .header("x-forwarded-for", "198.51.100.7")
            .body(axum::body::Body::from("{}"))
            .unwrap();
        let res = crate::api::master_router(app.clone())
            .oneshot(r)
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    }
    assert_eq!(count(), 0);
    // and a stranger's big upload is refused before its body is read
    let r = Request::post("/api/apps")
        .header("content-length", "209715200")
        .header("x-forwarded-for", "198.51.100.7")
        .body(axum::body::Body::empty())
        .unwrap();
    assert_eq!(
        crate::api::master_router(app.clone())
            .oneshot(r)
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    // the restore (128 MiB): a stranger, and an API token, are refused before a byte is read
    let r = Request::post("/api/restore")
        .header("content-length", "134217728")
        .header("x-forwarded-for", "198.51.100.7")
        .body(axum::body::Body::empty())
        .unwrap();
    assert_eq!(
        crate::api::master_router(app.clone())
            .oneshot(r)
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let tok = "kk-restore-token-0123456789abcdef";
    app.db.exec("INSERT INTO api_tokens(name,hash,prefix,scopes,created,expires) VALUES('t',?1,'kk',?2,?3,?4)", &[&sha256_hex(tok), &"admin", &now(), &(now() + 3600)]).unwrap();
    let r = Request::post("/api/restore")
        .header("content-length", "134217728")
        .header("authorization", format!("Bearer {}", tok))
        .header("x-forwarded-for", "198.51.100.7")
        .body(axum::body::Body::empty())
        .unwrap();
    assert_eq!(
        crate::api::master_router(app.clone())
            .oneshot(r)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    // a token without the settings scope gets no app upload read either
    let utok = "kk-users-token-0123456789abcdef";
    app.db.exec("INSERT INTO api_tokens(name,hash,prefix,scopes,created,expires) VALUES('u',?1,'kk',?2,?3,?4)", &[&sha256_hex(utok), &"users", &now(), &(now() + 3600)]).unwrap();
    let r = Request::post("/api/apps")
        .header("content-length", "209715200")
        .header("authorization", format!("Bearer {}", utok))
        .header("x-forwarded-for", "198.51.100.7")
        .body(axum::body::Body::empty())
        .unwrap();
    assert_eq!(
        crate::api::master_router(app.clone())
            .oneshot(r)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let r = Request::get("/api/users")
        .header("x-forwarded-proto", "http")
        .header("x-forwarded-for", "198.51.100.7")
        .body(axum::body::Body::empty())
        .unwrap();
    assert_eq!(
        crate::api::master_router(app.clone())
            .oneshot(r)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN,
        "plain http to the API"
    );
}

/// A stolen session is not enough for the security settings: the password again (step-up); and «2FA
/// required» stops a session from doing anything else until 2FA is on
#[tokio::test]
async fn security_changes_need_the_password_and_forced_2fa_blocks() {
    use tower::ServiceExt;
    let app = crate::test_app();
    app.db.set("admin_user", "admin");
    app.db
        .set("admin_pass", &util::hash_password("the-right-password"));
    let t = test_session(&app);
    let call = |m: Method, uri: &'static str, body: Value| {
        let (app, t) = (app.clone(), t.clone());
        async move {
            let r = Request::builder()
                .method(m)
                .uri(uri)
                .header("authorization", format!("Bearer {}", t))
                .header("content-type", "application/json")
                .header("x-forwarded-for", "203.0.113.50")
                .body(axum::body::Body::from(body.to_string()))
                .unwrap();
            crate::api::master_router(app)
                .oneshot(r)
                .await
                .unwrap()
                .status()
        }
    };
    let pol = json!({"ip_allow": "", "ip_deny": "", "session_hours": 24, "force_2fa": false});
    assert_eq!(
        call(Method::POST, "/api/security/policy", pol.clone()).await,
        StatusCode::FORBIDDEN
    );
    let mut wrong = pol.clone();
    wrong["current"] = json!("wrong-password");
    assert_eq!(
        call(Method::POST, "/api/security/policy", wrong).await,
        StatusCode::FORBIDDEN
    );
    let mut ok = pol.clone();
    ok["current"] = json!("the-right-password");
    assert_eq!(
        call(Method::POST, "/api/security/policy", ok).await,
        StatusCode::OK
    );
    // «2FA required» while 2FA is off (a restore, an old database): the session must turn it on first
    app.db.set("force_2fa", "1");
    // 2FA is not on yet: an ordinary admin call is refused, setting up 2FA is not
    assert_eq!(
        call(Method::GET, "/api/users", Value::Null).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            Method::POST,
            "/api/security/2fa/setup",
            json!({"current": "the-right-password"})
        )
        .await,
        StatusCode::OK
    );
    // the pending secret ends after 10 minutes
    app.db.set(
        "totp_pending_at",
        &(now() - TOTP_PENDING_SECS - 1).to_string(),
    );
    assert_eq!(
        call(
            Method::POST,
            "/api/security/2fa/enable",
            json!({"code": "000000"})
        )
        .await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(app.db.get("totp_pending"), "");
    // session-only actions wait for 2FA too (only its setup is open)
    let short = json!({"current": "the-right-password", "password": "short-pass1"});
    assert_eq!(
        call(Method::POST, "/api/security/password", short.clone()).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(Method::DELETE, "/api/bot", Value::Null).await,
        StatusCode::FORBIDDEN
    );
    app.db.set("force_2fa", "0");
    // a too short password is refused
    assert_eq!(
        call(Method::POST, "/api/security/password", short).await,
        StatusCode::BAD_REQUEST
    );
    // the IP lists are addresses or networks; a field left out keeps its value
    app.db.set("session_hours", "48");
    assert_eq!(
        call(
            Method::POST,
            "/api/security/policy",
            json!({"current": "the-right-password", "ip_deny": "10.0.0.0/33"})
        )
        .await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            Method::POST,
            "/api/security/policy",
            json!({"current": "the-right-password", "ip_deny": "nonsense"})
        )
        .await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            Method::POST,
            "/api/security/policy",
            json!({"current": "the-right-password", "ip_deny": "10.0.0.0/8, 2001:db8::/32"})
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(
        (app.db.get("ip_deny"), app.db.get("session_hours")),
        ("10.0.0.0/8, 2001:db8::/32".into(), "48".into())
    );
    // a relay header on the login or the admin surface is refused; on a relayed path it is allowed
    assert!(!relay_path("/api/login", "/api/login") && !relay_path("/api/users", "/api/users"));
    assert!(relay_path("/sub/h/abc", "/sub/h/abc") || !crate::subiran::allowed_path("/sub/h/abc"));
    let r = Request::builder()
        .method(Method::POST)
        .uri("/api/login")
        .header("x-kanki-relay", "1.2.3.4;0;x")
        .header("content-type", "application/json")
        .header("x-forwarded-for", "203.0.113.51")
        .body(axum::body::Body::from("{}"))
        .unwrap();
    assert_eq!(
        crate::api::master_router(app.clone())
            .oneshot(r)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    // the bots' in-process names cannot be an admin's
    assert!(
        reserved_admin_name("bot-admin")
            && reserved_admin_name("report-bot")
            && reserved_admin_name("token:x")
            && reserved_admin_name("telegram:5")
            && !reserved_admin_name("admin")
    );
}

/// The admin page's session: an HttpOnly cookie that counts only with the page's own header, and ends after
/// it was idle
#[tokio::test]
async fn the_session_cookie_needs_the_admin_header_and_ends_when_idle() {
    use tower::ServiceExt;
    let app = crate::test_app();
    app.db.set("admin_user", "admin");
    app.db
        .set("admin_pass", &util::hash_password("the-right-password"));
    let r = Request::post("/api/login")
        .header("content-type", "application/json")
        .header("x-forwarded-for", "203.0.113.60")
        .body(axum::body::Body::from(
            json!({"username": "admin", "password": "the-right-password"}).to_string(),
        ))
        .unwrap();
    let res = crate::api::master_router(app.clone())
        .oneshot(r)
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let set = res
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        set.contains("HttpOnly") && set.contains("Secure") && set.contains("SameSite=Strict"),
        "{}",
        set
    );
    let body = axum::body::to_bytes(res.into_body(), 1 << 16)
        .await
        .unwrap();
    assert!(
        !String::from_utf8_lossy(&body).contains("token"),
        "the page never sees the session"
    );
    let tok = set
        .split(';')
        .next()
        .unwrap()
        .split_once('=')
        .unwrap()
        .1
        .to_string();
    let me = |admin: bool| {
        let (app, tok) = (app.clone(), tok.clone());
        async move {
            let mut r = Request::get("/api/me")
                .header("cookie", format!("{}={}", SESSION_COOKIE, tok))
                .header("x-forwarded-for", "203.0.113.60");
            if admin {
                r = r.header(ADMIN_HEADER, "1");
            }
            crate::api::master_router(app)
                .oneshot(r.body(axum::body::Body::empty()).unwrap())
                .await
                .unwrap()
                .status()
        }
    };
    assert_eq!(me(true).await, StatusCode::OK);
    assert_eq!(
        me(false).await,
        StatusCode::UNAUTHORIZED,
        "a cookie alone (another site's form) is nothing"
    );
    app.db
        .exec(
            "UPDATE sessions SET last_seen=?1",
            &[&(now() - SESSION_IDLE_MIN * 60 - 5)],
        )
        .unwrap();
    assert_eq!(me(true).await, StatusCode::UNAUTHORIZED, "idle too long");
}

/// An open page asks many times a minute: its session is written down once a minute, and ends as before when it is idle
#[test]
fn a_use_is_written_down_once_a_minute() {
    let app = crate::test_app();
    let tok = test_session(&app);
    app.db.exec("INSERT INTO api_tokens(name,hash,prefix,scopes,created,expires) VALUES('t',?1,'kk','admin',0,?2)", &[&sha256_hex("kk_live"), &(now() + 600)]).unwrap();
    let ask = |t: &str| {
        let mut h = HeaderMap::new();
        h.insert("authorization", format!("Bearer {}", t).parse().unwrap());
        identify(&app, &h).is_some()
    };
    let changes = || app.db.count("SELECT total_changes()");
    for (t, table, col) in [
        (tok.as_str(), "sessions", "last_seen"),
        ("kk_live", "api_tokens", "last_used"),
    ] {
        let at = || app.db.count(&format!("SELECT {} FROM {}", col, table));
        let set = |v: i64| {
            app.db
                .exec(&format!("UPDATE {} SET {}=?1", table, col), &[&v])
                .unwrap();
        };
        // used a moment ago: many more uses write nothing
        let was = now() - TOUCH_EVERY + 20;
        set(was);
        let before = changes();
        for _ in 0..50 {
            assert!(ask(t));
        }
        assert_eq!((at(), changes()), (was, before), "{}", table);
        // a minute later: once
        set(now() - TOUCH_EVERY);
        let before = changes();
        for _ in 0..50 {
            assert!(ask(t));
        }
        assert!(now() - at() < 20, "{}", table);
        assert_eq!(changes(), before + 1, "{}", table);
        // the clock was set back: it does not stay in the future
        set(now() + 5_000);
        assert!(ask(t));
        assert!(at() <= now(), "{}", table);
    }
    // the shortest idle limit there is
    app.db.set("session_idle_min", "1");
    let idle = |s: i64| {
        app.db
            .exec("UPDATE sessions SET last_seen=?1", &[&(now() - s)])
            .unwrap();
        ask(&tok)
    };
    assert!(idle(5 * 60 - 20));
    assert!(app.db.count("SELECT last_seen FROM sessions") > now() - 20);
    assert!(!idle(5 * 60 + 5));
}

#[test]
fn an_api_token_stops_at_its_end() {
    let app = crate::test_app();
    let ins = |t: &str, exp: i64| {
        app.db.exec("INSERT INTO api_tokens(name,hash,prefix,scopes,created,expires) VALUES('t',?1,'kk',?2,?3,?4)", &[&sha256_hex(t), &"admin", &now(), &exp]).unwrap();
    };
    ins("kk_live", now() + 60);
    ins("kk_dead", now() - 1);
    ins("kk_never", 0);
    let who = |t: &str| {
        let mut h = HeaderMap::new();
        h.insert("authorization", format!("Bearer {}", t).parse().unwrap());
        identify_with(&app, &h, false).map(|x| x.0)
    };
    assert_eq!(who("kk_live").as_deref(), Some("token:t"));
    assert!(who("kk_dead").is_none() && who("kk_never").is_none());
}

#[test]
fn address_headers_count_only_from_this_machine() {
    let peer = |ip: &str| {
        let mut r = Request::builder()
            .uri("/api/login")
            .header("x-forwarded-for", "127.0.0.1")
            .body(axum::body::Body::empty())
            .unwrap();
        r.extensions_mut()
            .insert(axum::extract::ConnectInfo(std::net::SocketAddr::new(
                ip.parse().unwrap(),
                5000,
            )));
        trust_proxy_only(&mut r);
        client_ip(r.headers())
    };
    assert_eq!(peer("203.0.113.9"), "203.0.113.9");
    assert_eq!(peer("127.0.0.1"), "127.0.0.1");
    // a call from inside the program (no peer): as it is
    let mut r = Request::builder()
        .uri("/")
        .header("x-forwarded-for", "198.51.100.1")
        .body(axum::body::Body::empty())
        .unwrap();
    trust_proxy_only(&mut r);
    assert_eq!(client_ip(r.headers()), "198.51.100.1");
}

#[test]
fn a_used_code_step_is_not_taken_again() {
    assert!(step_is_new(101, 100));
    assert!(!step_is_new(100, 100) && !step_is_new(99, 100));
}

#[test]
fn names_of_keys_and_tokens_are_reserved() {
    assert!(reserved_admin_name("api-key") && reserved_admin_name("token:x"));
    assert!(!reserved_admin_name("admin") && !reserved_admin_name(""));
}

#[test]
fn tries_at_once_still_stop_at_five() {
    let mut m = std::collections::HashMap::new();
    for _ in 0..MAX_FAILS {
        count_fail(&mut m, "1.2.3.4");
    }
    assert!(matches!(m.get("1.2.3.4"), Some((n, _)) if *n >= MAX_FAILS));
}

#[test]
fn the_dummy_hash_has_the_real_work() {
    assert!(DUMMY_HASH.starts_with(&format!("pbkdf2${}$", util::PBKDF2_ITERS)));
    assert!(!util::check_password(DUMMY_HASH, "anything"));
}
