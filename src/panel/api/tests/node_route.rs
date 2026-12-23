use axum::http::StatusCode;
use serde_json::{json, Value};
use tower::ServiceExt;

async fn call(
    app: &std::sync::Arc<crate::App>,
    t: &str,
    m: &str,
    uri: &str,
    body: Value,
) -> (StatusCode, Value) {
    let mut r = axum::http::Request::builder()
        .method(m)
        .uri(uri)
        .header("content-type", "application/json")
        .header("x-forwarded-for", "203.0.113.72");
    if !t.is_empty() {
        r = r.header("authorization", format!("Bearer {}", t));
    }
    let res = crate::api::master_router(app.clone())
        .oneshot(r.body(axum::body::Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let st = res.status();
    let b = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (st, serde_json::from_slice(&b).unwrap_or_default())
}

/// the panel server keeps its own address, token and certificate; another server's address is checked
/// like a new one's (no loopback, no metadata, a scheme)
#[tokio::test]
async fn a_node_edit_cannot_point_the_panel_at_itself() {
    let app = crate::test_app();
    let t = crate::auth::test_session(&app);
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode) VALUES('n1','DE','https://5.5.5.1:2096','','tok','panel')", &[]).unwrap();
    for bad in [
        "http://127.0.0.1:2096",
        "https://169.254.169.254",
        "ftp://5.5.5.2",
        "5.5.5.2:2096",
    ] {
        let (st, _) = call(&app, &t, "PUT", "/api/nodes/n1", json!({ "address": bad })).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{}", bad);
        assert_eq!(app.db.node("n1").unwrap().address, "https://5.5.5.1:2096");
    }
    if app.db.node("local").is_none() {
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode) VALUES('local','Main','http://127.0.0.1:2096','','ltok','panel')", &[]).unwrap();
    }
    let local = app.db.node("local").unwrap();
    for b in [
        json!({ "address": "https://5.5.5.3:2096" }),
        json!({ "token": "other-token" }),
        json!({ "insecure": !local.insecure }),
    ] {
        let (st, _) = call(&app, &t, "PUT", "/api/nodes/local", b.clone()).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{}", b);
    }
    let after = app.db.node("local").unwrap();
    assert_eq!(
        (after.address, after.token, after.insecure),
        (local.address, local.token, local.insecure)
    );
    // its name may change
    let (st, _) = call(
        &app,
        &t,
        "PUT",
        "/api/nodes/local",
        json!({ "name": "Main" }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    // no session: refused
    let (st, _) = call(&app, "", "PUT", "/api/nodes/n1", json!({ "name": "x" })).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    // a server that is not there
    let (st, _) = call(&app, &t, "DELETE", "/api/nodes/n-missing", json!({})).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

/// Regression: a new address (a domain without DNS, or one its certificate does not name) was saved at once and
/// the panel lost the server. Now it is saved only once the server answers there; else nothing changes.
#[tokio::test]
async fn a_node_keeps_its_address_when_the_new_one_does_not_answer() {
    let app = crate::test_app_env(&[("ALLOW_PRIVATE_NODES", "1")]);
    let t = crate::auth::test_session(&app);
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode) VALUES('n9','SE','https://5.5.5.1:2096','','tok','panel')", &[]).unwrap();
    // a "server" on this machine's own network address (loopback is refused before any call) that hangs up
    // on every connection, like a certificate for another name: nothing leaves this machine
    let ip = {
        let u = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        u.connect("10.255.255.255:9").unwrap();
        u.local_addr().unwrap().ip()
    };
    assert!(!ip.is_loopback() && !ip.is_unspecified(), "{}", ip);
    let l = tokio::net::TcpListener::bind((ip, 0)).await.unwrap();
    let new = format!("https://{}", l.local_addr().unwrap());
    let hang_up = tokio::spawn(async move {
        while let Ok((c, _)) = l.accept().await {
            drop(c);
        }
    });
    let before = app.db.node("n9").unwrap();
    for b in [
        json!({ "address": new }),
        json!({ "address": new, "name": "Sweden" }),
    ] {
        let (st, v) = call(&app, &t, "PUT", "/api/nodes/n9", b.clone()).await;
        assert_eq!(st, StatusCode::BAD_GATEWAY, "{} {}", b, v);
    }
    let after = app.db.node("n9").unwrap();
    assert_eq!(
        (after.address, after.token, after.name),
        (before.address, before.token, before.name)
    );
    // a field that does not move it is saved without asking the server
    let (st, _) = call(
        &app,
        &t,
        "PUT",
        "/api/nodes/n9",
        json!({ "name": "Sweden" }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(app.db.node("n9").unwrap().name, "Sweden");
    hang_up.abort();
}

/// one bad field refuses the whole save; DNS servers are IP addresses and links are https:// addresses
#[tokio::test]
async fn settings_are_checked_whole_before_any_is_saved() {
    let app = crate::test_app();
    let t = crate::auth::test_session(&app);
    for bad in [
        json!({ "panel_name": "X", "dns": "1.1.1.1, evil.example.com" }),
        json!({ "panel_name": "X", "dns": "1.1.1.1\nPostUp = rm -rf /" }),
        json!({ "panel_name": "X", "sub_base": "http://sub.example.com" }),
        json!({ "panel_name": "X", "sub_base": "https://a.example.com/\r\nX: y" }),
        json!({ "panel_name": "X", "endpoint": "a.example.com:443" }),
        json!({ "panel_name": "X", "update_repo": "../evil" }),
        json!({ "panel_name": "X", "def_days": "abc" }),
        json!({ "panel_name": "X", "def_gb": "-1" }),
        json!({ "panel_name": "X", "def_conns": "1.5" }),
        json!({ "panel_name": "X", "mtu_budget": "9000" }),
    ] {
        let (st, _) = call(&app, &t, "PUT", "/api/settings", bad.clone()).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{}", bad);
        assert_ne!(app.db.get("panel_name"), "X", "{}", bad);
    }
    let (st, v) = call(&app, &t, "PUT", "/api/settings", json!({ "panel_name": "X", "dns": "1.1.1.1,2606:4700::1111", "sub_base": "https://sub.example.com/", "def_days": "45", "def_gb": "" })).await;
    assert_eq!(st, StatusCode::OK, "{}", v);
    assert_eq!(
        (
            app.db.get("panel_name"),
            app.db.get("dns"),
            app.db.get("sub_base")
        ),
        (
            "X".into(),
            "1.1.1.1, 2606:4700::1111".into(),
            "https://sub.example.com".into()
        )
    );
    assert_eq!(app.db.get("def_days"), "45");
    assert!(
        !super::valid_repo("a/..")
            && !super::valid_repo("./b")
            && super::valid_repo("kanki/kanki-panel")
    );
}

/// an account that is off gets no config and no link; a server that is off or has no Hysteria2 gives 404
#[tokio::test]
async fn only_an_active_account_gets_configs_and_links() {
    let app = crate::test_app();
    let info = json!({ "hy2_port": "8443", "wg_pub": "c2VydmVy", "wg_port": "51820" }).to_string();
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online) VALUES('n1','DE','https://5.5.5.1:2096','5.5.5.1','tok','custom',?1,1)", &[&info]).unwrap();
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online,enabled) VALUES('n2','FR','https://5.5.5.2:2096','5.5.5.2','tok','custom',?1,1,0)", &[&info]).unwrap();
    let u = app
        .db
        .create_user("act", 0.0, 30, 1, "hy2,wg,awg,xray", "n1,n2", "", 0)
        .unwrap();
    let uri = |node: &str, proto: &str| {
        format!(
            "/api/config/{}/{}?sub={}&node={}",
            u.id,
            proto,
            u.sub_code(),
            node
        )
    };
    let (st, _) = call(&app, "", "GET", &uri("n1", "hysteria2"), json!(null)).await;
    assert_eq!(st, StatusCode::OK);
    assert!(!super::v2_links(&app, &u).is_empty());
    let (st, _) = call(&app, "", "GET", &uri("n2", "hysteria2"), json!(null)).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "a server that is off");
    let (st, _) = call(&app, "", "GET", &uri("n1", "vless"), json!(null)).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    app.db
        .exec("UPDATE users SET enabled=0 WHERE id=?1", &[&u.id])
        .unwrap();
    let off = app.db.user(u.id).unwrap();
    let (st, _) = call(&app, "", "GET", &uri("n1", "hysteria2"), json!(null)).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert!(
        super::v2_links(&app, &off).is_empty() && super::other_app_links(&app, &off).is_empty()
    );
    assert!(super::amnezia_configs(&app, &off).await.is_empty());
    assert_eq!(super::host_port("2001:db8::1", "443"), "[2001:db8::1]:443");
}

/// taking a server off everyone never leaves an account with an empty list (= every server)
#[tokio::test]
async fn unassigning_a_server_never_opens_every_server() {
    let app = crate::test_app();
    let t = crate::auth::test_session(&app);
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode) VALUES('n1','DE','https://5.5.5.1:2096','','tok','panel')", &[]).unwrap();
    let only = app
        .db
        .create_user("only-n1", 0.0, 30, 1, "wg", "n1", "", 0)
        .unwrap();
    let both = app
        .db
        .create_user("both", 0.0, 30, 1, "wg", "n1,local", "", 0)
        .unwrap();
    let all = app
        .db
        .create_user("all", 0.0, 30, 1, "wg", "", "", 0)
        .unwrap();
    let (st, _) = call(&app, &t, "POST", "/api/nodes/n1/unassign-all", json!({})).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(app.db.user(only.id).unwrap().nodes, "local");
    assert_eq!(app.db.user(both.id).unwrap().nodes, "local");
    assert_eq!(app.db.user(all.id).unwrap().nodes, "");
    assert!(!app.db.node("n1").unwrap().accept_all);
    let (st, _) = call(&app, &t, "POST", "/api/nodes/n1/assign-all", json!({})).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(app.db.user(only.id).unwrap().nodes, "local,n1");
    assert!(app.db.node("n1").unwrap().accept_all);
}

/// a server's join token speaks for that server only: it cannot take over another one's node, and a refused join
/// gives the token back
#[tokio::test]
async fn a_join_token_cannot_take_over_another_servers_node() {
    const T: &str = "join-token-of-one-server-0123456789";
    let app = crate::test_app();
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode) VALUES('n-de','DE','https://5.5.5.9:2096','','tok','panel')", &[]).unwrap();
    crate::agents::save_servers(
        &app,
        &[
            crate::agents::TServer {
                id: "s-de".into(),
                name: "DE".into(),
                node: "n-de".into(),
                ..Default::default()
            },
            crate::agents::TServer {
                id: "s-nl".into(),
                name: "NL".into(),
                join: T.into(),
                join_exp: crate::util::now() + 3600,
                ..Default::default()
            },
        ],
    );
    let (st, _) = call(
        &app,
        "",
        "POST",
        "/join/register",
        json!({ "token": T, "address": "https://5.5.5.9:2096", "node_token": "new-token" }),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(app.db.node("n-de").unwrap().token, "tok");
    let nl = crate::agents::servers(&app)
        .into_iter()
        .find(|s| s.id == "s-nl")
        .unwrap();
    assert_eq!(nl.join, T, "given back");
    let (st, _) = call(
        &app,
        "",
        "POST",
        "/join/register",
        json!({ "token": "wrong", "address": "https://5.5.5.9:2096", "node_token": "x" }),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}
