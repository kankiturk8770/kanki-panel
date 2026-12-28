//! Signed requests over HTTP (3.65): a node's agent routes and the server agents' reports refuse what is
//! unsigned, old, changed or sent twice; the bare token of before is refused where it is no longer valid.

use crate::App;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

const NODE_TOKEN: &str = "node-secret-0123456789abcdef0123456789";

async fn send(router: axum::Router, r: Request<Body>) -> (StatusCode, String) {
    let res = router.oneshot(r).await.unwrap();
    let st = res.status();
    let b = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (st, String::from_utf8_lossy(&b).to_string())
}

fn node_req(path: &str, body: &[u8], sign_with: Option<&str>, bare: Option<&str>) -> Request<Body> {
    let mut r = Request::post(path).header("content-type", "application/json");
    if let Some(k) = sign_with {
        for (h, v) in crate::sign::headers(k, "POST", path, body) {
            r = r.header(h, v);
        }
    }
    if let Some(t) = bare {
        r = r.header("X-Node-Token", t);
    }
    r.body(Body::from(body.to_vec())).unwrap()
}

#[tokio::test]
async fn a_node_takes_only_requests_the_panel_signed() {
    let app = crate::test_app_env(&[("NODE_TOKEN", NODE_TOKEN)]);
    let router = || crate::api::node_router(app.clone());
    // a body that does nothing on this machine: a port that is no port is refused before anything is touched
    let body = br#"{"wg":"not-a-port"}"#;
    let path = "/agent/ports";
    // nothing, the bare token of before, a wrong key: 401 before any handler runs
    for (sign, bare) in [
        (None, None),
        (None, Some(NODE_TOKEN)),
        (Some("not-the-token"), None),
        (Some(""), None),
    ] {
        let (st, b) = send(router(), node_req(path, body, sign, bare)).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED, "{:?} {:?}: {}", sign, bare, b);
    }
    // the right signature passes, once
    let r = node_req(path, body, Some(NODE_TOKEN), None);
    let replay = {
        let mut x = Request::post(path).header("content-type", "application/json");
        for (k, v) in r.headers() {
            x = x.header(k, v);
        }
        x.body(Body::from(body.to_vec())).unwrap()
    };
    let (st, b) = send(router(), r).await;
    assert_ne!(st, StatusCode::UNAUTHORIZED, "{}", b);
    let (st, b) = send(router(), replay).await;
    assert_eq!(
        (st, b.contains("replayed")),
        (StatusCode::UNAUTHORIZED, true),
        "{}",
        b
    );
    // signed for one body, sent with another: refused
    let mut r = Request::post(path).header("content-type", "application/json");
    for (k, v) in crate::sign::headers(NODE_TOKEN, "POST", path, body) {
        r = r.header(k, v);
    }
    let (st, _) = send(
        router(),
        r.body(Body::from(br#"{"wg":"also-not-a-port"}"#.to_vec()))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    // signed for another route: refused
    let mut r = Request::post("/agent/remove").header("content-type", "application/json");
    for (k, v) in crate::sign::headers(NODE_TOKEN, "POST", path, b"") {
        r = r.header(k, v);
    }
    let (st, _) = send(router(), r.body(Body::empty()).unwrap()).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    // a node without a token takes nothing at all
    let bare = crate::test_app();
    let (st, _) = send(
        crate::api::node_router(bare),
        node_req(path, body, Some(""), None),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn an_oversized_request_is_refused_before_it_is_read_whole() {
    let app = crate::test_app_env(&[("NODE_TOKEN", NODE_TOKEN)]);
    let big = vec![b'x'; 3 * 1024 * 1024];
    let (st, _) = send(
        crate::api::node_router(app),
        node_req("/agent/sync", &big, Some(NODE_TOKEN), None),
    )
    .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
}

/// 4.6.1: a sync of many users (3 MB: some 9000) reaches a node, in the clear and sealed; that much is read from nobody
/// but the panel, and there is an end for the panel too
#[tokio::test]
async fn a_node_reads_a_big_request_only_from_the_panel() {
    let node = crate::test_app_env(&[("NODE_TOKEN", NODE_TOKEN)]);
    let router = || crate::api::node_router(node.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    let r = router();
    let server = tokio::spawn(async move { axum::serve(l, r).await });
    let panel = crate::test_app();
    let body = json!({ "wg": "not-a-port", "pad": "x".repeat(3 << 20) });
    for (id, info) in [("n1", "{}"), ("n2", "{\"seal\":true}")] {
        panel.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online,endpoint_mode,accept_all,info) VALUES(?1,'DE',?2,'',?3,1,'panel',1,?4)", &[&id, &addr, &NODE_TOKEN, &info]).unwrap();
        let n = panel.db.node(id).unwrap();
        let v = crate::nodecall::remote_post_json(&panel, &n, "/agent/ports", &body)
            .await
            .unwrap();
        assert_eq!(v["ok"], json!(false), "{}: {}", id, v);
        assert!(!v.to_string().contains("too large"), "{}: {}", id, v);
    }
    server.abort();
    // (what is sent, the size it is signed for, with which key)
    let limit = crate::api::NODE_SYNC_MAX;
    for (len, signed_for, key) in [
        (3 << 20, 3 << 20, "not-the-token"),
        (3 << 20, (3 << 20) - 1, NODE_TOKEN),
        (limit + 1, limit + 1, NODE_TOKEN),
    ] {
        let raw = vec![b' '; len];
        let mut hs = crate::sign::headers(key, "POST", "/agent/ports", &raw);
        hs.extend(crate::sign::size_header(
            key,
            &hs,
            "POST",
            "/agent/ports",
            signed_for,
        ));
        let rq = hs
            .into_iter()
            .fold(
                Request::post("/agent/ports").header("content-length", len),
                |r, (k, v)| r.header(k, v),
            )
            .body(Body::from(raw))
            .unwrap();
        let (st, _) = send(router(), rq).await;
        assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE, "{} {}", len, signed_for);
    }
}

fn add_server(app: &Arc<App>, id: &str, token: &str, signed: bool) {
    let mut list = crate::agents::servers(app);
    list.push(crate::agents::TServer {
        id: id.into(),
        name: id.into(),
        token: token.into(),
        signed,
        ..Default::default()
    });
    crate::agents::save_servers(app, &list);
}

fn report(body: &Value, sign_with: Option<&str>) -> Request<Body> {
    let raw = serde_json::to_vec(body).unwrap();
    let mut r =
        Request::post(crate::agents::REPORT_PATH).header("content-type", "application/json");
    if let Some(k) = sign_with {
        for (h, v) in crate::sign::headers(k, "POST", crate::agents::REPORT_PATH, &raw) {
            r = r.header(h, v);
        }
    }
    r.body(Body::from(raw)).unwrap()
}

#[tokio::test]
async fn a_server_agent_signs_its_reports_and_cannot_go_back() {
    let app = crate::test_app();
    let tok = "agent-secret-0123456789abcdef01234567";
    add_server(&app, "sg1", tok, false);
    let router = || crate::api::master_router(app.clone());
    // an agent from before: the bare token still works while it never signed
    let (st, b) = send(
        router(),
        report(
            &json!({"id": "sg1", "token": tok, "version": "3.64.0"}),
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{}", b);
    let (st, _) = send(
        router(),
        report(
            &json!({"id": "sg1", "token": "wrong", "version": "3.64.0"}),
            None,
        ),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // a signature with another key, or none matching the body: refused
    let (st, _) = send(
        router(),
        report(
            &json!({"id": "sg1", "version": "3.65.0"}),
            Some("another-key"),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    // signed: taken, and the server is marked
    let (st, b) = send(
        router(),
        report(&json!({"id": "sg1", "version": "3.65.0"}), Some(tok)),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{}", b);
    assert!(crate::agents::servers(&app)
        .iter()
        .any(|s| s.id == "sg1" && s.signed));
    // from now on the bare token is not enough, even the right one (a stolen token of an old log)
    let (st, b) = send(
        router(),
        report(
            &json!({"id": "sg1", "token": tok, "version": "3.64.0"}),
            None,
        ),
    )
    .await;
    assert_eq!(
        (st, b.contains("unsigned")),
        (StatusCode::UNAUTHORIZED, true),
        "{}",
        b
    );
    // not JSON: refused before anything
    let (st, _) = send(
        router(),
        Request::post(crate::agents::REPORT_PATH)
            .body(Body::from("not json"))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[test]
fn hysteria_must_send_this_machines_key_once_it_has_one() {
    let key = "k".repeat(48);
    assert!(
        !crate::api::hy2_key_ok(None, false, None),
        "3.68: no key file is no login (fail closed)"
    );
    assert!(
        crate::api::hy2_key_ok(None, true, None),
        "an older Hysteria kept without the key on purpose"
    );
    assert!(crate::api::hy2_key_ok(
        Some(&key),
        false,
        Some(&format!("k={}", key))
    ));
    assert!(crate::api::hy2_key_ok(
        Some(&key),
        true,
        Some(&format!("x=1&k={}", key))
    ));
    for q in [None, Some(""), Some("k="), Some("k=kkk"), Some("kk=x")] {
        assert!(!crate::api::hy2_key_ok(Some(&key), true, q), "{:?}", q);
    }
}

/// A signed request (method POST to `path`) with the given body, and its nonce
fn signed_req(path: &str, body: &Value, key: &str) -> (Request<Body>, String) {
    let raw = serde_json::to_vec(body).unwrap();
    let hs = crate::sign::headers(key, "POST", path, &raw);
    let nonce = hs
        .iter()
        .find(|(k, _)| *k == crate::sign::NONCE)
        .map(|(_, v)| v.clone())
        .unwrap();
    let mut r = Request::post(path).header("content-type", "application/json");
    for (h, v) in hs {
        r = r.header(h, v);
    }
    (r.body(Body::from(raw)).unwrap(), nonce)
}

/// status, headers as reqwest has them (what the agent checks), body
async fn send_h(
    router: axum::Router,
    r: Request<Body>,
) -> (StatusCode, reqwest::header::HeaderMap, Vec<u8>) {
    let res = router.oneshot(r).await.unwrap();
    let st = res.status();
    let mut h = reqwest::header::HeaderMap::new();
    for (k, v) in res.headers() {
        h.insert(k.clone(), v.clone());
    }
    let b = axum::body::to_bytes(res.into_body(), 64 << 20)
        .await
        .unwrap();
    (st, h, b.to_vec())
}

/// 3.69: the panel's answer to a signed report is signed with the server's token and bound to that report: the
/// agent checks it (a changed answer, or the answer to another report, is refused); the «gone» of a removed
/// server is signed with its old token, so a man in the middle cannot make an agent uninstall itself
#[tokio::test]
async fn the_panel_signs_its_answers_to_the_agents() {
    let app = crate::test_app();
    let tok = "agent-secret-for-replies-0123456789abcd";
    add_server(&app, "sr1", tok, true);
    let router = || crate::api::master_router(app.clone());
    let (r, nonce) = signed_req(
        crate::agents::REPORT_PATH,
        &json!({"id": "sr1", "version": "3.69.0"}),
        tok,
    );
    let (st, h, body) = send_h(router(), r).await;
    assert_eq!(st, StatusCode::OK);
    assert!(crate::sign::reply_signed(&h));
    assert_eq!(
        crate::sign::verify_reply(tok, &nonce, &h, 200, &body, crate::util::now()),
        Ok(())
    );
    // a byte of the answer changed (another tunnel list): refused
    let mut bad = body.clone();
    bad[1] ^= 1;
    assert!(crate::sign::verify_reply(tok, &nonce, &h, 200, &bad, crate::util::now()).is_err());
    // the same answer played back to the next report: refused
    let (_, other) = signed_req(crate::agents::REPORT_PATH, &json!({"id": "sr1"}), tok);
    assert!(crate::sign::verify_reply(tok, &other, &h, 200, &body, crate::util::now()).is_err());
    // removed: the «gone» is signed with the token it had
    crate::agents::delete_server(&app, "sr1").unwrap();
    let (r, nonce) = signed_req(
        crate::agents::REPORT_PATH,
        &json!({"id": "sr1", "version": "3.69.0"}),
        tok,
    );
    let (st, h, body) = send_h(router(), r).await;
    assert_eq!(st, StatusCode::GONE);
    assert_eq!(
        crate::sign::verify_reply(tok, &nonce, &h, 410, &body, crate::util::now()),
        Ok(())
    );
    // 3.85: a report signed with another key is refused, unsigned: only the removed server moves its removal on
    let (r, _) = signed_req(
        crate::agents::REPORT_PATH,
        &json!({"id": "sr1"}),
        "not-the-token",
    );
    let (st, h, _) = send_h(router(), r).await;
    assert_eq!(
        (st, crate::sign::reply_signed(&h)),
        (StatusCode::UNAUTHORIZED, false)
    );
    // 4.6.3: its time is over: a server like any other this panel never had, told nothing that removes anything
    app.db.set("tun_removed", "{\"sr1\":1}");
    crate::agents::drop_old_removed(&app);
    let (r, _) = signed_req(crate::agents::REPORT_PATH, &json!({"id": "sr1"}), tok);
    let (st, h, _) = send_h(router(), r).await;
    assert_eq!(
        (st, crate::sign::reply_signed(&h)),
        (StatusCode::NOT_FOUND, false)
    );
}

/// 3.69: the downloads of a server agent (program, Xray): signed, or the body token only until that server signed
/// one; another server's token or key opens nothing. A file that is not a pinned release is 400: the request got
/// past the check
#[tokio::test]
async fn agent_downloads_are_signed_and_cannot_go_back_to_the_body_token() {
    let app = crate::test_app();
    let (tok, other) = (
        "agent-secret-dl-0123456789abcdef0123",
        "agent-secret-other-0123456789abcdef",
    );
    add_server(&app, "sd1", tok, true);
    add_server(&app, "sd2", other, true);
    let router = || crate::api::master_router(app.clone());
    let path = crate::xray::panel::XRAYBIN_PATH;
    let check = json!({"id": "sd1", "zip": "not-a-release.zip"});
    // no token, a wrong one, another server's: refused
    for t in ["", "wrong", other] {
        let mut b = check.clone();
        b["token"] = json!(t);
        let (st, _) = send(
            router(),
            Request::post(path)
                .header("content-type", "application/json")
                .body(Body::from(b.to_string()))
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{}", t);
    }
    // an agent from before: the body token still works
    let mut b = check.clone();
    b["token"] = json!(tok);
    let (st, body) = send(
        router(),
        Request::post(path)
            .header("content-type", "application/json")
            .body(Body::from(b.to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{}", body);
    // signed with another server's key: refused; with its own: taken, answer signed
    let (r, _) = signed_req(path, &check, other);
    assert_eq!(send(router(), r).await.0, StatusCode::UNAUTHORIZED);
    let (r, _) = signed_req(path, &check, tok);
    assert_eq!(send(router(), r).await.0, StatusCode::BAD_REQUEST);
    // from now on the body token is refused for this server, the other one keeps it
    let (st, _) = send(
        router(),
        Request::post(path)
            .header("content-type", "application/json")
            .body(Body::from(b.to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let mut b2 = json!({"id": "sd2", "zip": "not-a-release.zip"});
    b2["token"] = json!(other);
    let (st, _) = send(
        router(),
        Request::post(path)
            .header("content-type", "application/json")
            .body(Body::from(b2.to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // the program: asked without an update request is refused (signed or not), and never handed out unsigned
    let (r, _) = signed_req(
        crate::agents::BINARY_PATH,
        &json!({"id": "sd1", "arch": std::env::consts::ARCH}),
        tok,
    );
    assert_eq!(send(router(), r).await.0, StatusCode::CONFLICT);
    // kanki-tunnel's program: unsigned refused; signed but with no update asked for, refused
    let (st, _) = send(
        router(),
        Request::post(crate::agents::ktupdate::KT_PATH)
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"id": "sd1", "token": tok, "arch": crate::agents::ktupdate::ARCH})
                    .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (r, _) = signed_req(
        crate::agents::ktupdate::KT_PATH,
        &json!({"id": "sd1", "arch": crate::agents::ktupdate::ARCH}),
        tok,
    );
    assert_eq!(send(router(), r).await.0, StatusCode::CONFLICT);
    // concurrent signed requests: each nonce once
    let (r, _) = signed_req(path, &check, tok);
    let (parts, body) = r.into_parts();
    let raw = axum::body::to_bytes(body, 1 << 16).await.unwrap();
    let mut jobs = vec![];
    for _ in 0..8 {
        let mut x = Request::post(path);
        for (k, v) in parts.headers.iter() {
            x = x.header(k, v);
        }
        let r = x.body(Body::from(raw.clone())).unwrap();
        jobs.push(tokio::spawn(send(router(), r)));
    }
    let mut ok = 0;
    for j in jobs {
        if j.await.unwrap().0 == StatusCode::BAD_REQUEST {
            ok += 1;
        }
    }
    assert_eq!(ok, 1);
}

/// 3.69: a node signs its answers (bound to the panel's request); the panel refuses a changed one, and once a node
/// signed, an unsigned one; a node that took a signed request never gets the bare token again
#[tokio::test]
async fn node_answers_are_signed_and_the_ratchet_holds() {
    let node = crate::test_app_env(&[("NODE_TOKEN", NODE_TOKEN)]);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    let r = crate::api::node_router(node.clone());
    tokio::spawn(async move {
        axum::serve(
            l,
            r.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
    });
    let panel = crate::test_app();
    // the node's info, signed both ways
    let info = crate::nodecall::remote_info_res(&panel, &addr, NODE_TOKEN, false)
        .await
        .expect("signed info");
    assert!(info.is_object());
    assert_eq!(
        crate::nodecall::node_sig(&panel, &addr),
        crate::nodecall::NodeSig {
            signed: true,
            replies: true
        }
    );
    // a wrong token: the node refuses (401), and the panel never falls back to the bare token for it
    let e = crate::nodecall::remote_info_res(&panel, &addr, "not-the-node-token", false)
        .await
        .unwrap_err();
    assert!(e.contains("401") || e.contains("answer"), "{}", e);
    // a server that answers unsigned at that address now (a man in the middle, a rolled back node): refused
    let l2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = format!("http://{}", l2.local_addr().unwrap());
    let fake = axum::Router::new().route(
        "/agent/info",
        axum::routing::get(|| async { axum::Json(json!({"version": "9.9.9"})) }),
    );
    tokio::spawn(async move { axum::serve(l2, fake).await });
    // first contact with the fake: unsigned is taken (a node from before 3.69) …
    assert!(
        crate::nodecall::remote_info_res(&panel, &addr2, NODE_TOKEN, false)
            .await
            .is_ok()
    );
    // … but not at an address whose node already signed
    panel.db.set(
        "node_sig",
        &json!({ addr2.clone(): {"signed": true, "replies": true} }).to_string(),
    );
    let e = crate::nodecall::remote_info_res(&panel, &addr2, NODE_TOKEN, false)
        .await
        .unwrap_err();
    assert!(e.contains("not signed"), "{}", e);
}

/// 3.85: the bare token goes only to a node that reported a version from before 3.65 and never signed; a node
/// with no version, one that ever signed an answer, or a ratchet setting that does not read never gets it
#[tokio::test]
async fn the_bare_token_is_never_given_to_a_node_that_is_not_known_to_be_old() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let bare = Arc::new(AtomicUsize::new(0));
    let seen = bare.clone();
    // a «node» that refuses every signed request with an unsigned 401 and counts the bare tokens it is sent
    let fake = axum::Router::new().route(
        "/agent/sync",
        axum::routing::post(move |h: axum::http::HeaderMap| {
            let seen = seen.clone();
            async move {
                if h.contains_key("x-node-token") {
                    seen.fetch_add(1, Ordering::SeqCst);
                    (StatusCode::OK, "{}")
                } else {
                    (StatusCode::UNAUTHORIZED, "")
                }
            }
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, fake).await });
    let panel = crate::test_app();
    let node = |version: &str| {
        panel
            .db
            .exec("DELETE FROM nodes WHERE id='old1'", &[])
            .unwrap();
        let info = if version.is_empty() {
            "{}".to_string()
        } else {
            json!({ "version": version }).to_string()
        };
        panel.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,info) VALUES('old1','DE',?1,'','tok-0123456789abcdef0123456789',?2)", &[&addr, &info]).unwrap();
        panel.db.node("old1").unwrap()
    };
    let sync = |n: crate::db::Node| {
        let p = panel.clone();
        async move { crate::nodecall::remote_post(&p, &n, "/agent/sync").await }
    };
    // no version known (just added, info lost): no bare token
    assert!(sync(node("")).await.is_none());
    assert_eq!(bare.load(Ordering::SeqCst), 0);
    // a node that ever signed an answer, whatever version it shows now: no bare token
    panel.db.set(
        "node_sig",
        &json!({ "old1": {"signed": false, "replies": true} }).to_string(),
    );
    assert!(sync(node("3.60.0")).await.is_none());
    assert_eq!(bare.load(Ordering::SeqCst), 0);
    // the ratchet setting does not read: every node is held to signing, and nothing writes over it
    panel.db.set("node_sig", "{not json");
    assert!(sync(node("3.60.0")).await.is_none());
    assert_eq!(bare.load(Ordering::SeqCst), 0);
    assert_eq!(
        crate::nodecall::node_sig(&panel, "old1"),
        crate::nodecall::NodeSig {
            signed: true,
            replies: true
        }
    );
    assert_eq!(panel.db.get("node_sig"), "{not json");
    // a node that reported 3.60 and never signed: the bare token, as before 3.65
    panel.db.set("node_sig", "");
    assert!(sync(node("3.60.0")).await.is_some());
    assert_eq!(bare.load(Ordering::SeqCst), 1);
}

/// A sealed request to a node: (request, its nonce). `nonce_for_seal` lets a test bind the body to another nonce.
fn sealed_req(
    path: &str,
    plain: &[u8],
    key: &str,
    nonce_for_seal: Option<&str>,
    enc: &str,
    tamper: bool,
) -> (Request<Body>, String) {
    let nonce = crate::sign::new_nonce();
    let mut sealed = crate::sign::seal_body(
        key,
        crate::sign::Way::Request,
        nonce_for_seal.unwrap_or(&nonce),
        plain,
    )
    .unwrap();
    if tamper {
        let last = sealed.len() - 1;
        sealed[last] ^= 1;
    }
    let mut r = Request::post(path)
        .header("content-type", "application/json")
        .header(crate::sign::ENC, enc);
    for (h, v) in crate::sign::headers_with(key, &nonce, "POST", path, &sealed) {
        r = r.header(h, v);
    }
    (r.body(Body::from(sealed)).unwrap(), nonce)
}

/// 3.85.2: over plain http the panel seals what it sends a node; the node opens it only after the signature
/// checked out, answers sealed (bound to the request), and refuses a sealed body that was changed, bound to
/// another request, sealed another way or sent twice
#[tokio::test]
async fn a_sealed_request_is_opened_and_answered_sealed() {
    let app = crate::test_app_env(&[("NODE_TOKEN", NODE_TOKEN)]);
    let router = || crate::api::node_router(app.clone());
    let path = "/agent/ports";
    let plain = br#"{"wg":"not-a-port"}"#;
    // the same request unsealed: what the handler answers
    let res = router()
        .oneshot(node_req(path, plain, Some(NODE_TOKEN), None))
        .await
        .unwrap();
    let want = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    // sealed: the handler sees the plain body; the answer is sealed and signed for this request
    let (r, nonce) = sealed_req(path, plain, NODE_TOKEN, None, crate::sign::ENC_V1, false);
    let replay = {
        let mut x = Request::post(path);
        for (k, v) in r.headers() {
            x = x.header(k, v);
        }
        x
    };
    let res = router().oneshot(r).await.unwrap();
    let (st, h) = (res.status(), res.headers().clone());
    let body = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        h.get(crate::sign::ENC).and_then(|v| v.to_str().ok()),
        Some(crate::sign::ENC_V1)
    );
    assert_ne!(body, want, "the answer went out in the clear");
    let mut rh = reqwest::header::HeaderMap::new();
    for (k, v) in h.iter() {
        rh.insert(
            reqwest::header::HeaderName::from_bytes(k.as_str().as_bytes()).unwrap(),
            reqwest::header::HeaderValue::from_bytes(v.as_bytes()).unwrap(),
        );
    }
    crate::sign::verify_reply(
        NODE_TOKEN,
        &nonce,
        &rh,
        st.as_u16(),
        &body,
        crate::util::now(),
    )
    .unwrap();
    assert_eq!(
        crate::sign::open_body(NODE_TOKEN, crate::sign::Way::Reply, &nonce, &body).as_deref(),
        Some(&want[..])
    );
    // the answer does not open as a request, nor for another request
    assert!(crate::sign::open_body(NODE_TOKEN, crate::sign::Way::Request, &nonce, &body).is_none());
    assert!(crate::sign::open_body(
        NODE_TOKEN,
        crate::sign::Way::Reply,
        &crate::sign::new_nonce(),
        &body
    )
    .is_none());
    // sent again: refused before it is opened
    let (st, _) = send(router(), replay.body(Body::from(vec![0u8; 40])).unwrap()).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    // changed (and signed again by someone with the token? no: signed by us, the box itself fails), bound to another
    // nonce, an unknown sealing, sealed with another key: 400 or 401, the handler never runs
    let other = crate::sign::new_nonce();
    for (r, why) in [
        (
            sealed_req(path, plain, NODE_TOKEN, None, crate::sign::ENC_V1, true).0,
            "changed",
        ),
        (
            sealed_req(
                path,
                plain,
                NODE_TOKEN,
                Some(&other),
                crate::sign::ENC_V1,
                false,
            )
            .0,
            "other nonce",
        ),
        (
            sealed_req(path, plain, NODE_TOKEN, None, "2", false).0,
            "unknown sealing",
        ),
    ] {
        let (st, b) = send(router(), r).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{}: {}", why, b);
    }
    let (st, _) = send(
        router(),
        sealed_req(
            path,
            plain,
            "not-the-token",
            None,
            crate::sign::ENC_V1,
            false,
        )
        .0,
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    // the node says it opens sealed bodies
    assert_eq!(crate::apply::local_info(&app)["seal"], json!(true));
}

#[test]
fn a_sealed_body_needs_its_key_way_and_nonce() {
    let n = crate::sign::new_nonce();
    let s = crate::sign::seal_body("k1", crate::sign::Way::Request, &n, b"secret users").unwrap();
    assert!(!s.windows(12).any(|w| w == b"secret users"));
    assert_eq!(
        crate::sign::open_body("k1", crate::sign::Way::Request, &n, &s).as_deref(),
        Some(&b"secret users"[..])
    );
    assert!(crate::sign::open_body("k2", crate::sign::Way::Request, &n, &s).is_none());
    assert!(crate::sign::open_body("k1", crate::sign::Way::Reply, &n, &s).is_none());
    assert!(crate::sign::open_body("k1", crate::sign::Way::Request, &n, &s[..20]).is_none());
    assert!(crate::sign::seal_body("", crate::sign::Way::Request, &n, b"x").is_none());
    // two seals of the same body differ (a fresh IV each time)
    assert_ne!(
        s,
        crate::sign::seal_body("k1", crate::sign::Way::Request, &n, b"secret users").unwrap()
    );
}

/// 3.85.2: the panel's own client seals what it sends a node over plain http (one that said it opens sealed bodies)
/// and opens the sealed answer: on the wire there is neither the request nor the answer in the clear
#[tokio::test]
async fn the_panel_seals_a_call_to_a_plain_http_node() {
    let node = crate::test_app_env(&[("NODE_TOKEN", NODE_TOKEN)]);
    let seen: Arc<std::sync::Mutex<Vec<Vec<u8>>>> = Arc::default();
    let s2 = seen.clone();
    let router = crate::api::node_router(node).layer(axum::middleware::from_fn(
        move |req: axum::extract::Request, next: axum::middleware::Next| {
            let s2 = s2.clone();
            async move {
                let (p, b) = req.into_parts();
                let b = axum::body::to_bytes(b, 1 << 20).await.unwrap();
                s2.lock().unwrap().push(b.to_vec());
                let res = next
                    .run(axum::extract::Request::from_parts(p, Body::from(b)))
                    .await;
                let (rp, rb) = res.into_parts();
                let rb = axum::body::to_bytes(rb, 1 << 20).await.unwrap();
                s2.lock().unwrap().push(rb.to_vec());
                axum::response::Response::from_parts(rp, Body::from(rb))
            }
        },
    ));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(l, router).await });
    let panel = crate::test_app();
    panel.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online,endpoint_mode,accept_all,info) VALUES('n1','DE',?1,'',?2,1,'panel',1,'{\"seal\":true}')", &[&addr, &NODE_TOKEN]).unwrap();
    let n = panel.db.node("n1").unwrap();
    let body = json!({ "wg": "not-a-port", "marker": "plaintext-marker-users" });
    let got = crate::nodecall::remote_post_json(&panel, &n, "/agent/ports", &body).await;
    server.abort();
    let got = got.expect("the sealed call failed");
    let wire = seen.lock().unwrap().clone();
    assert_eq!(wire.len(), 2);
    assert!(
        !wire[0].windows(9).any(|w| w == b"plaintext"),
        "the request went out in the clear"
    );
    // the answer opened on the panel is the handler's JSON, and it was not readable on the wire
    let plain = serde_json::to_vec(&got).unwrap();
    assert!(!plain.is_empty() && wire[1] != plain);
    assert!(
        serde_json::from_slice::<Value>(&wire[1]).is_err(),
        "the answer went out in the clear"
    );
}
