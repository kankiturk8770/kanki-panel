async fn body(r: axum::response::Response) -> String {
    String::from_utf8(
        axum::body::to_bytes(r.into_body(), 1 << 22)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap()
}

fn data_of(page: &str) -> serde_json::Value {
    let a = page
        .find("<script type=\"application/json\" id=\"data\">")
        .unwrap();
    let rest = &page[a..];
    let s = rest.find('>').unwrap() + 1;
    let e = rest.find("</script>").unwrap();
    let raw = &rest[s..e];
    assert!(
        !raw.contains('<') && !raw.contains('>') && !raw.contains('\u{2028}'),
        "{}",
        raw
    );
    serde_json::from_str(raw).unwrap()
}

/// 3.77: the browser's account page holds no secret in its markup or data, a value that closes the script block
/// or holds a template mark cannot break out, its V2Ray links come one at a time from `/v2l/<i>`, and the
/// app's sealed page keeps what the Kanki app reads
#[tokio::test]
async fn the_account_page_leaks_no_secret_and_cannot_be_broken_out_of() {
    use tower::ServiceExt;
    let app = crate::test_app();
    let info = r#"{"hy2_port":"8443","wg_pub":"Zm9vYmFyYmF6cXV4cXV1eGZvb2JhcmJhenF1eHF1dXg=","wg_port":"51820"}"#;
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online) VALUES('local','</script><script>alert(1)</script><!-- {{DATA}} \u{2028}','https://127.0.0.1:9','198.51.100.7','t','custom',?1,1)", &[&info]).unwrap();
    app.db.set(
        "exit_geo",
        &serde_json::json!({ "local": { "ip": "198.51.100.7", "cc": "DE" } }).to_string(),
    );
    let u = app
        .db
        .create_user("hyuser", 10.0, 30, 1, "xray,hy2", "", "", 0)
        .unwrap();
    let [link] = &super::v2_links(&app, &u)[..] else {
        panic!("one link, Hysteria2's");
    };
    let pass = link
        .split("://")
        .nth(1)
        .unwrap()
        .split('@')
        .next()
        .unwrap()
        .to_string();
    assert!(pass.len() >= 8);
    let web = body(super::sub_page_of(&app, &u, false)).await;
    assert!(
        !web.contains(&pass) && !web.contains("obfs-password=") && !web.contains("hysteria2://"),
        "the browser page carries a link"
    );
    // the server's address never reaches the page, and a name that is a script stays a text
    assert!(!web.contains("198.51.100.7") && !web.contains("<script>alert(1)"));
    // the data and the page's own script; nothing from elsewhere
    assert_eq!(
        web.matches("<script").count(),
        2,
        "only the page's own scripts"
    );
    assert!(!web.contains("<script src="));
    let d = data_of(&web);
    assert_eq!(
        (
            d["tier"].as_str(),
            d["v2"][0]["cc"].as_str(),
            d["v2"][0]["tags"][0].as_str(),
            d["v2"].as_array().map(|a| a.len())
        ),
        (Some("basic"), Some("DE"), Some("HY2"), Some(1))
    );
    // 4.2: the Kanki app's code is only in the bot
    assert!(d.get("code").is_none() && d.get("apk").is_none());
    // 3.78: a BASIC account's page has only the V2Ray fold
    assert_eq!(
        (
            d["sections"]["v2ray"].as_bool(),
            d["sections"]["amnezia"].as_bool(),
            d["sections"]["wg"].as_bool(),
            d["amnezia"].as_bool()
        ),
        (Some(true), Some(false), Some(false), Some(false))
    );
    assert!(
        d.get("nodes").is_none() && d.get("dns").is_none() && d.get("xray").is_none(),
        "no raw data dump: {}",
        d
    );
    assert!(
        d["link"].as_str().unwrap().contains("/sub/h/"),
        "the link to copy never holds the code"
    );
    // the page's «کپی» of a config fetches the real link, and its QR code
    let r = crate::api::master_router(app.clone())
        .oneshot(
            axum::http::Request::get(format!("/sub/{}/v2l/0", u.sub_code()))
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), axum::http::StatusCode::OK);
    assert_eq!(body(r).await, *link);
    let r = crate::api::master_router(app.clone())
        .oneshot(
            axum::http::Request::get(format!("/sub/kanki-{}-0000000000/v2l/0", u.id))
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(
        r.status(),
        axum::http::StatusCode::OK,
        "a wrong code gets nothing"
    );
    // the Kanki app's sealed page keeps the link in its data block (the app reads it there)
    let app_page = body(super::sub_page_of(&app, &u, true)).await;
    assert!(app_page.contains("\"hy2\""));
    // 3.80: «کپی همه کانفیگ‌ها»: every link, plain URIs one a line (not JSON, not base64); a wrong code gets nothing
    let all = |code: String| {
        let app = app.clone();
        async move {
            let r = crate::api::master_router(app)
                .oneshot(
                    axum::http::Request::get(format!("/sub/{}/v2all", code))
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            (
                r.status(),
                r.headers()
                    .get("content-type")
                    .map(|v| v.to_str().unwrap_or("").to_string())
                    .unwrap_or_default(),
                body(r).await,
            )
        }
    };
    let (st, ct, txt) = all(u.sub_code()).await;
    assert_eq!(
        (st, ct.as_str(), txt.as_str()),
        (
            axum::http::StatusCode::OK,
            "text/plain; charset=utf-8",
            link.as_str()
        )
    );
    assert_ne!(
        all(format!("kanki-{}-0000000000", u.id)).await.0,
        axum::http::StatusCode::OK
    );
    // a second server only for VIP: BASIC never gets its link, VIP gets both, each on its own line
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online,allowed_tiers) VALUES('vp','VIP SE','https://127.0.0.1:9','198.51.100.9','t','custom',?1,1,'vip')", &[&info]).unwrap();
    let mut geo = serde_json::json!({ "local": { "ip": "198.51.100.7", "cc": "DE" }, "vp": { "ip": "198.51.100.9", "cc": "SE" } });
    app.db.set("exit_geo", &geo.to_string());
    let (_, _, txt) = all(u.sub_code()).await;
    assert_eq!(
        txt.lines().count(),
        1,
        "BASIC: only its tier's server: {}",
        txt
    );
    assert!(!txt.contains("198.51.100.9"));
    let v = app
        .db
        .create_user("vipuser", 10.0, 30, 1, "xray,hy2,awg,wg,dns", "", "", 0)
        .unwrap();
    assert_eq!(v.tier(), crate::access::Tier::Vip);
    let (st, _, txt) = all(v.sub_code()).await;
    assert_eq!(st, axum::http::StatusCode::OK);
    let lines: Vec<&str> = txt.split('\n').collect();
    assert!(
        lines.len() >= 2
            && lines
                .iter()
                .all(|l| l.contains("://") && !l.trim().is_empty() && !l.contains('\r')),
        "{:?}",
        lines
    );
    assert!(txt.contains("198.51.100.9") && !txt.starts_with('{') && !txt.starts_with('['));
    assert!(
        lines.iter().all(|l| [
            "vless://",
            "vmess://",
            "trojan://",
            "ss://",
            "hysteria2://",
            "hy2://"
        ]
        .iter()
        .any(|p| l.starts_with(p))),
        "{:?}",
        lines
    );
    // 4.2: a Kanki VPN account has no page at all (its activation code is only in the bot); the same account from
    // before 3.82 keeps its configs there
    let r = super::sub_page_of(&app, &v, false);
    assert_eq!(r.status(), axum::http::StatusCode::NOT_FOUND);
    app.db
        .exec("UPDATE users SET strict=0 WHERE id=?1", &[&v.id])
        .unwrap();
    let old = app.db.user(v.id).unwrap();
    let d = data_of(&body(super::sub_page_of(&app, &old, false)).await);
    assert!(
        d["v2"].as_array().unwrap().iter().any(|c| c["cc"] == "SE")
            && d["sections"]["v2ray"] == true
    );
    geo["vp"]["cc"] = serde_json::json!("NL");
    app.db.set("exit_geo", &geo.to_string());
}

/// 4.2: an app the panel does not know by name got the page's HTML from the account's one link and showed no server
#[test]
fn only_a_browser_gets_the_page() {
    let ask = |ua: &str, accept: &str| {
        let mut h = axum::http::HeaderMap::new();
        h.insert("user-agent", ua.parse().unwrap());
        if !accept.is_empty() {
            h.insert("accept", accept.parse().unwrap());
        }
        super::v2_client(&h)
    };
    let html = "text/html,application/xhtml+xml,*/*;q=0.8";
    for ua in [
        "Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 Chrome/126 Mobile Safari/537.36",
        "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15",
    ] {
        assert!(!ask(ua, html) && !ask(ua, ""), "{}", ua);
        assert!(ask(ua, "*/*"), "an app with a browser's name: {}", ua);
    }
    for ua in [
        "v2rayNG/2.4.2",
        "v2raytun/android",
        "Happ/3.1",
        "NewApp/1.0",
    ] {
        assert!(ask(ua, "") && ask(ua, "*/*"), "{}", ua);
    }
    assert!(!ask("KankiVPN-Android/1.53.0", "*/*"));
}

/// «Time left» is a part of the account's own period (a 60-day account with 40 days left is not full), and the page's
/// renewal opens the bot that is really connected
#[test]
fn the_page_knows_the_period_and_the_bot() {
    let app = crate::test_app();
    let u = app
        .db
        .create_user("sixty", 10.0, 60, 1, "xray", "", "", 0)
        .unwrap();
    let made = u.created_at - 20 * 86400;
    app.db
        .exec(
            "UPDATE users SET created_at=?1 WHERE id=?2",
            &[&made, &u.id],
        )
        .unwrap();
    let u = app.db.user(u.id).unwrap();
    let d = crate::api::web_data(&app, &u);
    assert_eq!(
        (d["start_ts"].as_i64(), d["expires_ts"].as_i64()),
        (Some(made), Some(u.expires_at))
    );
    for (bot, link) in [
        ("", ""),
        ("Kankivpn_bot", "https://t.me/Kankivpn_bot?start=renew"),
        ("x\" onclick=\"y", ""),
    ] {
        app.db.set("bot_username", bot);
        assert_eq!(crate::api::web_data(&app, &u)["renew"], link, "{}", bot);
    }
}

#[test]
fn a_config_says_what_it_is() {
    let t = |l: &str| super::link_tags(l).join(" ");
    assert_eq!(
        t("vless://u@h:443?type=xhttp&security=reality&pbk=k#x"),
        "VLESS REALITY XHTTP"
    );
    assert_eq!(
        t("vless://u@h:443?encryption=none&type=tcp&security=reality#x"),
        "VLESS REALITY TCP"
    );
    assert_eq!(t("vless://u@h:2087?type=ws&security=tls#x"), "VLESS TLS WS");
    assert_eq!(t("hysteria2://p@h:8443/?obfs=salamander#x"), "HY2");
    // the port, for two that are alike in everything else
    let p = super::link_port;
    assert_eq!(p("hysteria2://p@h:8443/?obfs=salamander#x"), 8443);
    assert_eq!(p("vless://u@[2001:db8::1]:2053?type=ws#a@b:1"), 2053);
    for unreadable in ["vmess://eyJhZGQiOiJoIn0=", "vless://u@h", "x", ""] {
        assert_eq!(p(unreadable), 0, "{}", unreadable);
    }
}

#[test]
fn template_marks_are_filled_once_and_links_are_masked() {
    let out = super::fill(
        "a{{X}}b{{Y}}c{{Z}}",
        &[("X", "{{Y}}".to_string()), ("Y", "2".to_string())],
    );
    assert_eq!(out, "a{{Y}}b2c{{Z}}");
    assert_eq!(
        super::mask_uri(
            "hysteria2://secret@de.example.net:8443/?obfs=salamander&obfs-password=x#DE"
        ),
        "hysteria2://••••@de.example.net:8443"
    );
    assert_eq!(
        super::mask_uri("vless://uuid@1.2.3.4:443?security=reality&pbk=k#n"),
        "vless://••••@1.2.3.4:443"
    );
    assert_eq!(
        super::mask_uri("vmess://eyJhZGQiOiIxLjIuMy40In0="),
        "vmess://••••"
    );
    assert_eq!(
        super::script_json(&serde_json::json!({"a": "</script>&\u{2029}"})),
        "{\"a\":\"\\u003c/script\\u003e\\u0026\\u2029\"}"
    );
}

/// A browser's account page and `/json` without the app's seal have no link with a secret; the WireGuard files
/// carry readable names
#[tokio::test]
async fn the_browser_page_never_shows_app_only_protocols() {
    use tower::ServiceExt;
    let app = crate::test_app();
    let info = r#"{"wg_pub":"Zm9vYmFyYmF6cXV4cXV1eGZvb2JhcmJhenF1eHF1dXg=","wg_port":"51820","awg_pub":"Zm9vYmFyYmF6cXV4cXV1eGZvb2JhcmJhenF1eHF1dXg=","awg_port":"51821","hy2_port":"8443"}"#;
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info) VALUES('n1','DE','https://127.0.0.1:9','198.51.100.7','t','custom',?1)", &[&info]).unwrap();
    app.db.set(
        "exit_geo",
        &serde_json::json!({ "n1": { "ip": "198.51.100.7", "cc": "SE" } }).to_string(),
    );
    let u = app
        .db
        .create_user("mixer", 10.0, 30, 1, "wg,awg,hy2", "", "", 0)
        .unwrap();
    app.db
        .exec("UPDATE users SET tier='vip' WHERE id=?1", &[&u.id])
        .unwrap();
    let u = app.db.user(u.id).unwrap();
    // 3.82: a strict VIP account's page lists no file at all (the app only); one from before keeps its files
    assert!(crate::api::web_data(&app, &u)["wg"]
        .as_array()
        .unwrap()
        .is_empty());
    app.db
        .exec("UPDATE users SET strict=0 WHERE id=?1", &[&u.id])
        .unwrap();
    let u = app.db.user(u.id).unwrap();
    let web = body(super::sub_page_of(&app, &u, false)).await;
    assert!(
        !web.contains("\"dns\"") && !web.contains("hysteria2://"),
        "browser page leaks an app-only protocol or a secret link"
    );
    let d = data_of(&web);
    let files: Vec<&str> = d["wg"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["file"].as_str().unwrap())
        .collect();
    // AmneziaWG straight to the server (a browser gets no direct WireGuard): the country, never the address
    assert_eq!(files, vec!["Amz.SE.conf"]);
    // 4.1: a file only the Amnezia apps open is never listed as a WireGuard one
    assert_eq!(d["sections"]["wg"], false);
    assert!(d["amnezia"].as_bool().unwrap());
    // `/json` without the app's seal: no Hysteria2 link with its password, and Kanki DNS is gone for everyone
    let r = crate::api::master_router(app.clone())
        .oneshot(
            axum::http::Request::get(format!("/sub/{}/json", u.sub_code()))
                .header("user-agent", "Mozilla/5.0")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let j: serde_json::Value = serde_json::from_str(&body(r).await).unwrap();
    assert!(j.get("dns").is_none(), "{}", j);
    for n in j["nodes"].as_array().unwrap() {
        assert!(n.get("hy2").is_none(), "{}", n);
    }
    let mut only = serde_json::json!({ "nodes": [{ "id": "b", "protocols": ["hysteria2"], "hy2": "hysteria2://secret@x:1" }], "xray": [{ "link": "vless://s@x:1" }] });
    super::web_only(&mut only);
    assert_eq!(
        only,
        serde_json::json!({ "nodes": [{ "id": "b", "protocols": ["hysteria2"] }], "xray": [{}] })
    );
}

/// The one subscription link (`/sub/h/<hash>`): a V2Ray client gets the V2Ray subscription with the volume
/// header, a browser the account page
#[tokio::test]
async fn the_one_link_serves_v2ray_clients_and_browsers() {
    use tower::ServiceExt;
    let app = crate::test_app();
    let u = app
        .db
        .create_user("one1", 10.0, 30, 2, "xray,hy2", "", "", 0)
        .unwrap();
    let path = format!("/sub/h/{}", crate::sublink::hash_of(&app, &u));
    let get = |ua: &'static str| {
        let (app, path) = (app.clone(), path.clone());
        async move {
            crate::api::master_router(app)
                .oneshot(
                    axum::http::Request::get(path)
                        .header("user-agent", ua)
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
        }
    };
    let r = get("v2rayNG/1.9.30").await;
    assert_eq!(r.status(), axum::http::StatusCode::OK);
    let info = r.headers()["subscription-userinfo"]
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        info.contains("total=10737418240") && info.contains(&format!("expire={}", u.expires_at)),
        "{}",
        info
    );
    assert!(!body(r).await.contains("<html"));
    let r = get("Mozilla/5.0 (Linux; Android 14)").await;
    assert!(r.headers().get("subscription-userinfo").is_none());
    assert!(body(r).await.contains("KANKI VPN"));
}

/// The QR of the V2Ray subscription link: only for accounts with Xray or Hysteria2, only with a real code
#[tokio::test]
async fn the_v2_qr_is_only_for_v2ray_accounts() {
    use tower::ServiceExt;
    let app = crate::test_app();
    let v = app
        .db
        .create_user("vq", 10.0, 30, 1, "xray,hy2", "", "", 0)
        .unwrap();
    let g = app
        .db
        .create_user("gq", 10.0, 30, 1, "wg", "", "", 0)
        .unwrap();
    let get = |uri: String| {
        let app = app.clone();
        async move {
            crate::api::master_router(app)
                .oneshot(
                    axum::http::Request::get(uri)
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
        }
    };
    let r = get(format!("/sub/{}/v2qr", v.sub_code())).await;
    assert_eq!(r.status(), axum::http::StatusCode::OK);
    assert_eq!(r.headers()["content-type"], "image/svg+xml");
    assert_eq!(
        get(format!("/sub/{}/v2qr", g.sub_code())).await.status(),
        axum::http::StatusCode::NOT_FOUND
    );
    assert_ne!(
        get(format!("/sub/kanki-{}-{}/v2qr", v.id, g.code))
            .await
            .status(),
        axum::http::StatusCode::OK
    );
}
