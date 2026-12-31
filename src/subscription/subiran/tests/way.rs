//! The way of the hidden tunnel, from the page to what the controller is asked to hold
use super::*;
use crate::agents::TServer;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;

/// A panel with an Iran server `ir1`, both with a CDN domain
fn panel() -> Arc<App> {
    let app = crate::test_app();
    let ir = TServer {
        id: "ir1".into(),
        name: "IR".into(),
        addr: "ir.example.com".into(),
        cdn: "ir-cdn.example.com".into(),
        ..Default::default()
    };
    crate::agents::save_servers(&app, &[ir]);
    crate::agents::set_cdn(&app, "local", "p-cdn.example.com");
    crate::tunnelapi::test_set(vec![]);
    app
}

async fn call(app: &Arc<App>, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let r = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!("Bearer {}", crate::auth::test_session(app)),
        )
        .body(Body::from(body.to_string()))
        .unwrap();
    let r = crate::api::master_router(app.clone())
        .oneshot(r)
        .await
        .unwrap();
    let st = r.status();
    let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
    (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

fn way(transport: &str, mode: &str, via: &str, port: u16) -> Value {
    json!({ "transport": transport, "mode": mode, "via": via, "port": port })
}

/// Saves the page with this way for the tunnel (Null = an older page, which does not know it)
async fn put(app: &Arc<App>, way: Value) -> (StatusCode, String) {
    let mut b = json!({ "server": "ir1", "domain": "sub.example.shop", "port": 2053 });
    if !way.is_null() {
        b["way"] = way;
    }
    let (st, v) = call(app, "PUT", "/api/sub-iran", b).await;
    (st, v["error"].as_str().unwrap_or("").to_string())
}

/// The tunnel the panel asks the controller for, and the controller's copy of it as the panel reads it back
fn asked(app: &App) -> (Value, crate::tunnelapi::Tunnel) {
    let w = wanted(app, &settings(app)).unwrap().unwrap();
    let mut t: crate::tunnelapi::Tunnel = serde_json::from_value(w.clone()).unwrap();
    t.id = "h1".into();
    for end in [&mut t.entry, &mut t.exit] {
        *end = crate::tunnelapi::server_id(end);
    }
    (w, t)
}

#[tokio::test]
async fn the_way_the_admin_picks_is_what_the_controller_holds() {
    let app = panel();
    assert_eq!(put(&app, Value::Null).await.0, StatusCode::OK);
    let (w, old) = asked(&app);
    assert_eq!(
        (&w["mode"], &w["transport"]),
        (&json!("reverse"), &json!("tcp"))
    );
    // the customers have the link already
    let s = settings(&app);
    save(
        &app,
        &SubIran {
            ready: true,
            tunnel_id: "h1".into(),
            ..s
        },
    );
    let link = origin(&app).unwrap();
    // the Iran server connects, through the panel server's CDN
    assert_eq!(
        put(&app, way("wss", "direct", "cdn", 0)).await.0,
        StatusCode::OK
    );
    let (w, t) = asked(&app);
    for k in ["dial", "host", "sni"] {
        assert_eq!(w[k], "p-cdn.example.com", "{}", k);
    }
    assert_eq!((&w["mode"], &w["port"]), (&json!("direct"), &json!(2053)));
    assert_eq!(
        w["bind"], "127.0.0.1",
        "still only the Iran server's loopback"
    );
    // it is put in step once and then left alone: nothing of the old way comes back
    assert!(!same(&old, &w) && same(&t, &w));
    assert_eq!(
        origin(&app).as_deref(),
        Some(link.as_str()),
        "the customers' link"
    );
    // saved again by an older page, switched off and on again: the choice stays
    assert_eq!(put(&app, Value::Null).await.0, StatusCode::OK);
    assert!(same(&t, &asked(&app).0));
    let off = json!({ "server": "", "domain": "" });
    assert_eq!(
        call(&app, "PUT", "/api/sub-iran", off).await.0,
        StatusCode::OK
    );
    assert!(wanted(&app, &settings(&app)).unwrap().is_none());
    assert_eq!(put(&app, Value::Null).await.0, StatusCode::OK);
    let (_, page) = call(&app, "GET", "/api/sub-iran", Value::Null).await;
    assert_eq!(page["way"], way("wss", "direct", "cdn", 0));
    assert_eq!(page["tunnel_port"], 2053);
    // every protocol, either way, at the main address of the side that listens
    for tr in crate::subiran::way::TRANSPORTS {
        for (mode, dial) in [
            ("reverse", "sub.example.shop"),
            ("direct", "fi.example.com"),
        ] {
            let (st, e) = put(&app, way(tr, mode, "main", 24000)).await;
            assert_eq!(st, StatusCode::OK, "{} {}: {}", tr, mode, e);
            let (w, t) = asked(&app);
            assert_eq!((&w["transport"], &w["mode"]), (&json!(tr), &json!(mode)));
            assert_eq!((&w["dial"], &w["port"]), (&json!(dial), &json!(24000)));
            assert_eq!(
                (&w["host"], &w["sni"]),
                (&json!(""), &json!("")),
                "nothing of the CDN"
            );
            assert!(same(&t, &w), "{} {}", tr, mode);
        }
    }
}

#[tokio::test]
async fn a_way_that_cannot_work_is_refused_and_changes_nothing() {
    let app = panel();
    assert_eq!(
        put(&app, way("h2", "reverse", "main", 0)).await.0,
        StatusCode::OK
    );
    let before = settings(&app);
    // an inbound of the panel server, and another tunnel on the Iran server
    crate::tunnelapi::test_set(vec![crate::tunnelapi::Tunnel {
        id: "t1".into(),
        name: "other".into(),
        needs: vec![("local".into(), 8443, false), ("ir1".into(), 21000, true)],
        ..Default::default()
    }]);
    let mut more = way("wss", "direct", "main", 0);
    more["token"] = json!("x");
    let mut far = way("wss", "direct", "main", 0);
    far["port"] = json!(70000);
    for (bad, why) in [
        (way("kcp", "direct", "cdn", 0), "only the WSS"),
        (way("wss", "direct", "cdn", 8447), "a CDN passes only"),
        (way("wss", "direct", "cdn", 8443), "already used by other"),
        (way("hq", "reverse", "main", 21000), "already used by other"),
        (
            way("tcp", "reverse", "main", 2053),
            "the subscription link itself",
        ),
        (
            way("tcp", "reverse", "main", 80),
            "the subscription link itself",
        ),
        (way("quic", "reverse", "main", 0), "transport is one of"),
        (way("tcp", "both", "main", 0), "mode is"),
        (way("tcp", "direct", "own", 0), "via is"),
        (more, "way: only"),
        (far, "way:"),
        (json!("wss"), "a JSON object"),
    ] {
        let (st, e) = put(&app, bad.clone()).await;
        assert!(
            st.is_client_error() && e.contains(why),
            "{}: {} {}",
            bad,
            st,
            e
        );
        assert_eq!(settings(&app), before, "{}", bad);
    }
    // the same number is free where the other side or the other protocol listens
    for good in [
        way("tcp", "reverse", "main", 21000),
        way("hq", "reverse", "main", 2053),
        way("tcp", "direct", "main", 2053),
    ] {
        let (st, e) = put(&app, good.clone()).await;
        assert_eq!(st, StatusCode::OK, "{}: {}", good, e);
    }
    // no CDN domain at the side that would listen; one taken away later is said, never replaced by another way
    assert_eq!(
        put(&app, way("wss", "direct", "cdn", 0)).await.0,
        StatusCode::OK
    );
    crate::agents::set_cdn(&app, "local", "");
    assert!(put(&app, way("wss", "direct", "cdn", 0))
        .await
        .1
        .contains("no CDN address"));
    let e = wanted(&app, &settings(&app)).unwrap_err();
    assert!(e.contains("no CDN address"), "{}", e);
    // and nobody without a session
    let r = Request::put("/api/sub-iran")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({ "server": "", "domain": "" }).to_string(),
        ))
        .unwrap();
    let r = crate::api::master_router(app.clone())
        .oneshot(r)
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(settings(&app).server, "ir1");
}

#[tokio::test]
async fn the_panel_picks_a_port_only_when_none_is_written() {
    let app = panel();
    let held = |ports: &[(&str, u16)]| {
        crate::tunnelapi::test_set(vec![crate::tunnelapi::Tunnel {
            id: "t1".into(),
            needs: ports
                .iter()
                .map(|(s, p)| (s.to_string(), *p, false))
                .collect(),
            ..Default::default()
        }])
    };
    // the first free one; what others hold on the other server is not in its way
    held(&[("ir1", 8447), ("local", 8448)]);
    assert_eq!(
        put(&app, way("tcp", "reverse", "main", 0)).await.0,
        StatusCode::OK
    );
    assert_eq!(settings(&app).tunnel_port, 8448);
    // it stays while it fits, and moves when somebody else has it
    held(&[]);
    assert_eq!(
        put(&app, way("wss", "reverse", "main", 0)).await.0,
        StatusCode::OK
    );
    assert_eq!(settings(&app).tunnel_port, 8448);
    held(&[("local", 8448)]);
    assert_eq!(
        put(&app, way("wss", "direct", "main", 0)).await.0,
        StatusCode::OK
    );
    assert_eq!(settings(&app).tunnel_port, 8447);
    // through a CDN one of its ports, 443 only when it is written
    held(&[("local", 2053), ("local", 2083)]);
    assert_eq!(
        put(&app, way("wss", "direct", "cdn", 0)).await.0,
        StatusCode::OK
    );
    assert_eq!(settings(&app).tunnel_port, 2087);
    held(&[2053, 2083, 2087, 2096, 8443].map(|p| ("local", p)));
    let (st, e) = put(&app, way("wss", "direct", "cdn", 0)).await;
    assert!(
        st == StatusCode::CONFLICT && e.contains("no free port"),
        "{}",
        e
    );
    assert_eq!(
        put(&app, way("wss", "direct", "cdn", 443)).await.0,
        StatusCode::OK
    );
    assert_eq!(settings(&app).tunnel_port, 443);
}

/// Settings of a panel before 4.6.9 ask for the very tunnel that runs: an update changes nothing by itself
#[test]
fn an_update_leaves_the_tunnel_as_it_is() {
    let app = panel();
    app.db.set("sub_iran", &json!({ "server": "ir1", "domain": "sub.example.shop", "port": 2053, "tunnel_port": 8447, "tunnel_id": "h1", "token": "t", "ready": true }).to_string());
    let runs: crate::tunnelapi::Tunnel = serde_json::from_value(json!({
        "id": "h1", "name": "subiran", "entry": "ir1", "exit": "local", "kind": "link", "mode": "reverse",
        "transport": "tcp", "port": 8447, "conns": 4, "tcp": ["10855:8080", "10856:10857"], "target": "127.0.0.1",
        "dial": "sub.example.shop", "bind": "127.0.0.1", "enabled": true,
    }))
    .unwrap();
    assert!(same(&runs, &asked(&app).0));
    // the id of a tunnel that was just made is kept, also when the admin changed the port meanwhile
    let s = settings(&app);
    save(
        &app,
        &SubIran {
            tunnel_port: 8448,
            tunnel_id: String::new(),
            ..s
        },
    );
    keep_id(&app, "h2");
    assert_eq!(
        (
            settings(&app).tunnel_id.as_str(),
            settings(&app).tunnel_port
        ),
        ("h2", 8448)
    );
}

/// What the tunnels page would change is put back seconds later: it is refused there and says where to go
#[tokio::test]
async fn the_tunnels_page_does_not_change_the_tunnel_of_the_link() {
    let app = panel();
    assert_eq!(put(&app, Value::Null).await.0, StatusCode::OK);
    keep_id(&app, "h1");
    let body = json!({ "name": "subiran", "entry": "ir1", "exit": "local", "transport": "wss", "port": 8447, "tcp": ["10855:8080"] });
    for (method, body) in [("PUT", body.clone()), ("DELETE", Value::Null)] {
        let (st, v) = call(&app, method, "/api/tunnels/h1", body).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert!(v["error"].as_str().unwrap().contains("Settings"), "{}", v);
    }
    // any other tunnel goes on to the controller (none is set here)
    let (_, v) = call(&app, "PUT", "/api/tunnels/h2", body).await;
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("controller is not set"),
        "{}",
        v
    );
}

/// «Up» with nothing getting through is told from what the running tunnel measured, never from the verdict over the last
/// ten minutes nor from the last measurement before a change: those still speak of the way before
#[tokio::test]
async fn the_page_tells_the_loss_of_the_way_that_runs() {
    let app = panel();
    assert_eq!(put(&app, Value::Null).await.0, StatusCode::OK);
    keep_id(&app, "h1");
    let measured = |entry: &str, up: bool, quality: Value| {
        let route = json!({ "id": "h1", "entry": entry, "up": up, "quality": quality, "judged": { "window": { "n": 9, "loss": 55.0 }, "bad": true } });
        crate::tunnelapi::test_set_routes(vec![serde_json::from_value(route).unwrap()]);
    };
    let page = || async {
        let (_, v) = call(&app, "GET", "/api/sub-iran", Value::Null).await;
        (v["tunnel"].clone(), v["loss"].clone())
    };
    let at = |at: i64, loss: f64| json!({ "at": at, "n": 20, "loss": loss });
    measured("ir1", true, Value::Null);
    assert_eq!(page().await, (json!("up"), Value::Null), "not measured yet");
    measured("ir1", false, at(100, 100.0));
    assert_eq!(page().await, (json!("down"), Value::Null));
    measured("ir1", true, at(100, 100.0));
    assert_eq!(page().await, (json!("up"), json!(100.0)));
    // saved with nothing changed: the tunnel runs on, and so does what it measured
    assert_eq!(put(&app, Value::Null).await.0, StatusCode::OK);
    assert_eq!(page().await.1, json!(100.0));
    // another way: what the old one lost is not told as the new one's
    assert_eq!(
        put(&app, way("wss", "direct", "cdn", 0)).await.0,
        StatusCode::OK
    );
    assert_eq!(page().await.1, Value::Null);
    measured("ir1", true, at(160, 0.0));
    assert_eq!(page().await.1, json!(0.0));
    // nor what a tunnel measured that starts at another server
    measured("ir0", true, at(200, 100.0));
    assert_eq!(page().await.1, Value::Null);
}
