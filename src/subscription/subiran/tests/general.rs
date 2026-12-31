use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn the_panel_dials_the_subscription_domain_not_the_server_address() {
    let s = SubIran {
        server: "ir2".into(),
        domain: "s1s.example.shop".into(),
        port: 2053,
        tunnel_port: 8447,
        token: "t".into(),
        ready: true,
        tunnel_id: String::new(),
    };
    let w = want(&s, "127.0.0.1", 8080, None).unwrap();
    // the Iran server listens, the panel dials it by the subscription domain
    assert_eq!(w["entry"], "ir2");
    assert_eq!(w["exit"], crate::tunnelapi::PANEL_AGENT);
    assert_eq!(w["mode"], "reverse");
    assert_eq!(w["dial"], "s1s.example.shop");
    assert_eq!(w["port"], 8447);
    // its two ports reach the panel's web and TLS listeners and listen on the Iran server's loopback only
    assert_eq!(w["bind"], "127.0.0.1");
    assert_eq!(w["tcp"], json!(["10855:8080", "10856:10857"]));
    // the controller's copy of the same tunnel needs no change; another port or an open bind does
    let mut t = crate::tunnelapi::Tunnel {
        id: "x1".into(),
        name: TUNNEL_NAME.into(),
        entry: "ir2".into(),
        exit: "local".into(),
        kind: "link".into(),
        mode: "reverse".into(),
        transport: "tcp".into(),
        port: 8447,
        conns: 4,
        tcp: vec!["10855:8080".into(), "10856:10857".into()],
        target: "127.0.0.1".into(),
        dial: "s1s.example.shop".into(),
        bind: "127.0.0.1".into(),
        enabled: true,
        ..Default::default()
    };
    assert!(same(&t, &w));
    t.bind = String::new();
    assert!(!same(&t, &w));
    t.bind = "127.0.0.1".into();
    t.port = 8448;
    assert!(!same(&t, &w));
    // off: no tunnel at all
    assert!(want(&SubIran::default(), "127.0.0.1", 8080, None).is_none());
}

#[test]
fn with_a_cdn_domain_the_iran_server_dials_the_panel_through_it() {
    let s = SubIran {
        server: "ir2".into(),
        domain: "s1s.example.shop".into(),
        port: 2053,
        tunnel_port: 8447,
        ..Default::default()
    };
    let w = want(&s, "127.0.0.1", 8080, Some(("p.example.com", 8443))).unwrap();
    assert_eq!(w["mode"], "direct");
    assert_eq!(w["transport"], "wss");
    assert_eq!(w["port"], 8443);
    for k in ["dial", "host", "sni"] {
        assert_eq!(w[k], "p.example.com", "{}", k);
    }
    // still only the Iran server's loopback
    assert_eq!(w["bind"], "127.0.0.1");
    let mut t: crate::tunnelapi::Tunnel = serde_json::from_value(w.clone()).unwrap();
    t.exit = "local".into();
    assert!(same(&t, &w));
    // the CDN domain is taken away: the tunnel goes back, nothing of it stays
    assert!(!same(&t, &want(&s, "127.0.0.1", 8080, None).unwrap()));
    t.host = String::new();
    assert!(!same(&t, &w));
}

#[test]
fn the_port_behind_the_cdn_stays_and_is_never_443() {
    assert_eq!(cdn_port(None, |_| false), Some(2053));
    assert_eq!(cdn_port(None, |p| p == 2053), Some(2083));
    assert_eq!(cdn_port(Some(8443), |_| false), Some(8443));
    assert_eq!(cdn_port(Some(8443), |p| p == 8443), Some(2053));
    // the port of the old way, and the one Cloudflare may send to port 80
    assert_eq!(cdn_port(Some(8447), |_| false), Some(2053));
    assert_eq!(cdn_port(None, |p| p != 443), None);
}

#[test]
fn only_subscription_paths_pass() {
    for p in [
        "/sub/abc",
        "/sub/abc/raw",
        "/sub/abc/json",
        "/api/config/3/wg?sub=x&node=local",
        "/assets/font.woff2",
    ] {
        assert!(allowed_path(p), "{}", p);
    }
    for p in [
        "/",
        "/admin",
        "/api/users",
        "/sub",
        "/assets/../api/users",
        "/sub/%2e%2e/api/users",
        "//sub/x",
        "http://x/sub/a",
        "/sub/a\\..\\b",
    ] {
        assert!(!allowed_path(p), "{}", p);
    }
    // the panel's API and its own script never pass; the mini app's API does
    for p in [
        "/api/app/catalog",
        "/api/users",
        "/assets/panel/js/01.js",
        "/assets/panel",
    ] {
        assert!(!allowed_path(p), "{}", p);
    }
    for p in ["/tg/", "/tg/api/me", "/tg/api/buy", "/assets/app.css"] {
        assert!(allowed_path(p), "{}", p);
    }
    // only the apps' downloads, exactly: never an agent's files or a longer name
    for p in ["/dl/v2rayn-win", "/dl/amnezia-apk", "/dl/app/hiddify-mac"] {
        assert!(allowed_path(p), "{}", p);
        assert!(allowed_path(&format!("{}?v=1", p)), "{}", p);
        assert!(
            !allowed_path(&format!("{}/x", p)) && !allowed_path(&format!("{}x", p)),
            "{}",
            p
        );
    }
    for p in ["/dl/kanki-agent", "/dl/", "/dl/v2rayn-win.exe"] {
        assert!(!allowed_path(p), "{}", p);
    }
}

#[test]
fn posts_reach_only_the_mini_app_with_one_small_body() {
    let post = |path: &str, extra: &str| {
        proxy_head(
            &format!("POST {} HTTP/1.1\r\nHost: x\r\n{}\r\n", path, extra),
            "5.6.7.8",
            "",
        )
    };
    assert_eq!(
        post("/tg/api/buy", "Content-Length: 20\r\n").map(|x| x.1),
        Some(20)
    );
    assert_eq!(
        post("/tg/api/trial", "Content-Length: 0\r\n").map(|x| x.1),
        Some(0)
    );
    // never the panel's API, a public path that takes no body, or a body over the bound
    assert!(post("/api/app/trial", "Content-Length: 2\r\n").is_none());
    assert!(post("/sub/abc", "Content-Length: 2\r\n").is_none());
    assert!(post(
        "/tg/api/buy",
        &format!("Content-Length: {}\r\n", APP_BODY_MAX + 1)
    )
    .is_none());
    assert!(post("/tg/api/buy", "Transfer-Encoding: chunked\r\n").is_none());
    // a second length, also after a first of 0, would smuggle a request behind this one
    assert!(post("/tg/api/buy", "Content-Length: 0\r\nContent-Length: 40\r\n").is_none());
    assert!(post(
        "/tg/api/trial",
        "Content-Length: 5\r\nContent-Length: 5\r\n"
    )
    .is_none());
}

#[test]
fn head_is_rewritten_for_the_panel() {
    // a header hidden behind a bare line feed is refused (it would get past the filter)
    assert!(proxy_head(
        "GET /sub/abc HTTP/1.1\r\nUser-Agent: x\nX-Forwarded-For: 127.0.0.1\r\n\r\n",
        "5.6.7.8",
        ""
    )
    .is_none());
    assert!(proxy_head(
        "GET /sub/abc HTTP/1.1\r\nUser-Agent: x\rX-Forwarded-For: 127.0.0.1\r\n\r\n",
        "5.6.7.8",
        ""
    )
    .is_none());
    let h = "GET /sub/abc HTTP/1.1\r\nHost: sub.example.com:2053\r\nConnection: keep-alive\r\nX-Forwarded-For: 6.6.6.6\r\nUser-Agent: v2rayNG\r\n\r\n";
    let (out, _) = proxy_head(h, "5.6.7.8", "").unwrap();
    assert_eq!(out, "GET /sub/abc HTTP/1.1\r\nHost: sub.example.com:2053\r\nUser-Agent: v2rayNG\r\nX-Forwarded-For: 5.6.7.8\r\nX-Forwarded-Proto: https\r\nConnection: close\r\n\r\n");
    assert!(proxy_head("GET /admin HTTP/1.1\r\nHost: x\r\n\r\n", "1.1.1.1", "").is_none());
    assert!(proxy_head("POST /sub/abc HTTP/1.1\r\nHost: x\r\n\r\n", "1.1.1.1", "").is_none());
    // a POST of the mini app passes with its small body, never a big or chunked one, never elsewhere
    let (h2, n) = proxy_head("POST /tg/api/trial HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: 30\r\n\r\n", "1.1.1.1", "").unwrap();
    assert_eq!(n, 30);
    assert!(h2.contains("Content-Length: 30\r\n") && h2.contains("Content-Type: application/json"));
    assert!(proxy_head(
        "POST /tg/api/trial HTTP/1.1\r\nContent-Length: 5000\r\n\r\n",
        "1.1.1.1",
        ""
    )
    .is_none());
    assert!(proxy_head(
        "POST /tg/api/trial HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
        "1.1.1.1",
        ""
    )
    .is_none());
    assert!(proxy_head(
        "POST /tg/api/trial HTTP/1.1\r\nContent-Length: 5\r\nContent-Length: 9\r\n\r\n",
        "1.1.1.1",
        ""
    )
    .is_none());
    assert!(proxy_head(
        "POST /api/users HTTP/1.1\r\nContent-Length: 5\r\n\r\n",
        "1.1.1.1",
        ""
    )
    .is_none());
    assert_eq!(
        proxy_head("GET /tg/api/shop HTTP/1.1\r\n\r\n", "1.1.1.1", "").map(|x| x.1),
        Some(0)
    );
    assert!(proxy_head("GET /app/return?t=x HTTP/1.1\r\n\r\n", "1.1.1.1", "").is_none());
    assert!(proxy_head("GET /sub/abc HTTP/2\r\n\r\n", "1.1.1.1", "").is_none());
    assert!(proxy_head(
        "GET /sub/abc HTTP/1.1\r\nHost: x\r\n folded\r\n\r\n",
        "1.1.1.1",
        ""
    )
    .is_none());
}

/// The Kanki app through the relay: GET /sub/me with the code in X-Kanki-Sub and a sealed answer asked for
/// (X-Kanki-Device + X-Kanki-Seal), and a config download with Authorization: Bearer, reach the real panel
/// router unchanged and come back 200 (sealed with the code and device the app sent)
#[tokio::test]
async fn the_app_headers_pass_the_relay() {
    let app = crate::test_app();
    let u = app
        .db
        .create_user("relayuser", 0.0, 0, 1, "wg", "", "", 0)
        .unwrap();
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up = l.local_addr().unwrap().to_string();
    let router = crate::api::master_router(app.clone());
    tokio::spawn(async move {
        let _ = axum::serve(
            l,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    save(
        &app,
        &SubIran {
            token: "relay-tunnel-token-0123456789".into(),
            ..Default::default()
        },
    );
    let key = relay_key(&settings(&app));
    let ask = |head: String| {
        let (up, key) = (up.clone(), key.clone());
        async move {
            let (mut cli, srv) = tokio::io::duplex(4 << 20);
            let t = tokio::spawn(async move { relay(srv, "203.0.113.7".into(), &up, &key).await });
            cli.write_all(head.as_bytes()).await.unwrap();
            let mut out = Vec::new();
            cli.read_to_end(&mut out).await.unwrap();
            t.await.unwrap().unwrap();
            String::from_utf8_lossy(&out).to_string()
        }
    };
    let code = u.sub_code();
    let dev = "phone-relay-0001";
    let me = ask(format!(
            "GET /sub/me HTTP/1.1\r\nHost: relay.example:2053\r\nUser-Agent: KankiVPN-Android\r\nX-Kanki-Sub: {code}\r\nX-Kanki-Device: {dev}\r\nX-Kanki-Seal: kseal1\r\n\r\n"
        ))
        .await;
    assert!(
        me.starts_with("HTTP/1.1 200"),
        "{}",
        &me[..me.len().min(200)]
    );
    let body = me.split("\r\n\r\n").nth(1).unwrap_or("");
    assert!(
        body.starts_with("kseal1."),
        "the answer is sealed for the app"
    );
    // the bare /sub/<code> path of an older app, and a wrong code (404, not a redirect)
    let old = ask(format!(
        "GET /sub/{code} HTTP/1.1\r\nHost: r\r\nUser-Agent: KankiVPN-Android\r\n\r\n"
    ))
    .await;
    assert!(old.starts_with("HTTP/1.1 200"));
    let miss =
        ask("GET /sub/me HTTP/1.1\r\nHost: r\r\nX-Kanki-Sub: kanki-1-wrongwrong\r\n\r\n".into())
            .await;
    assert!(
        miss.starts_with("HTTP/1.1 404"),
        "{}",
        &miss[..miss.len().min(80)]
    );
    // admin paths never pass
    let admin =
        ask("GET /api/users HTTP/1.1\r\nHost: r\r\nAuthorization: Bearer x\r\n\r\n".into()).await;
    assert!(admin.starts_with("HTTP/1.1 404"));
}

/// 3.69: the relay's signed client address: taken only for exactly the request it was made for, once, recently,
/// with this panel's key; the limits then count that client, not the relay
#[tokio::test]
async fn the_relay_signs_its_clients_address() {
    use axum::http::{HeaderMap, HeaderValue};
    let app = crate::test_app();
    save(
        &app,
        &SubIran {
            token: "relay-tunnel-token-abcdef012345".into(),
            ..Default::default()
        },
    );
    let key = relay_key(&settings(&app));
    let now = crate::util::now();
    let hm = |client: &str, v: &str| {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", HeaderValue::from_str(client).unwrap());
        h.insert(RELAY_HEADER, HeaderValue::from_str(v).unwrap());
        h
    };
    let v = relay_header(&key, "203.0.113.20", "GET", "/sub/x", now);
    assert_eq!(
        verified_client(&app, &hm("203.0.113.20", &v), "GET", "/sub/x", now).as_deref(),
        Some("203.0.113.20")
    );
    // the same header again (captured): refused
    assert_eq!(
        verified_client(&app, &hm("203.0.113.20", &v), "GET", "/sub/x", now),
        None
    );
    // another address, path or method under a good header: refused
    let v = relay_header(&key, "203.0.113.20", "GET", "/sub/x", now);
    assert_eq!(
        verified_client(&app, &hm("203.0.113.21", &v), "GET", "/sub/x", now),
        None
    );
    assert_eq!(
        verified_client(&app, &hm("203.0.113.20", &v), "GET", "/sub/y", now),
        None
    );
    assert_eq!(
        verified_client(&app, &hm("203.0.113.20", &v), "HEAD", "/sub/x", now),
        None
    );
    // old, another key, junk
    let old = relay_header(&key, "203.0.113.20", "GET", "/sub/x", now - RELAY_SKEW - 5);
    assert_eq!(
        verified_client(&app, &hm("203.0.113.20", &old), "GET", "/sub/x", now),
        None
    );
    let other = relay_header("another-key", "203.0.113.20", "GET", "/sub/x", now);
    assert_eq!(
        verified_client(&app, &hm("203.0.113.20", &other), "GET", "/sub/x", now),
        None
    );
    assert_eq!(
        verified_client(&app, &hm("203.0.113.20", "v1;x;y;z"), "GET", "/sub/x", now),
        None
    );
    // through the whole panel from an address that is not this machine (PANEL_BIND public): a signed relay
    // request counts its client; an unsigned one with a made-up address counts the sender
    use tower::ServiceExt;
    let send = |xff: &str, relay: Option<String>| {
        let mut r = axum::http::Request::get("/sub/me")
            .header("x-kanki-sub", "kanki-1-nosuchcode000")
            .header("x-forwarded-for", xff);
        if let Some(v) = relay {
            r = r.header(RELAY_HEADER, v);
        }
        let mut r = r.body(axum::body::Body::empty()).unwrap();
        r.extensions_mut()
            .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                [198, 51, 100, 40],
                5555,
            ))));
        crate::api::master_router(app.clone()).oneshot(r)
    };
    let signed = relay_header(&key, "203.0.113.30", "GET", "/sub/me", crate::util::now());
    assert_eq!(
        send("203.0.113.30", Some(signed)).await.unwrap().status(),
        axum::http::StatusCode::NOT_FOUND
    );
    assert!(
        crate::limit::over("sub_miss", "203.0.113.30", 1, 3600),
        "the relayed client is counted"
    );
    assert_eq!(
        send("203.0.113.31", None).await.unwrap().status(),
        axum::http::StatusCode::NOT_FOUND
    );
    assert!(
        !crate::limit::over("sub_miss", "203.0.113.31", 1, 3600),
        "a made-up address is not believed"
    );
    assert!(
        crate::limit::over("sub_miss", "198.51.100.40", 1, 3600),
        "the sender is counted"
    );
}

#[test]
fn link_base_hides_443() {
    assert_eq!(
        link_base("sub.example.net", 2053),
        "https://sub.example.net:2053"
    );
    assert_eq!(link_base("sub.example.net", 443), "https://sub.example.net");
}
