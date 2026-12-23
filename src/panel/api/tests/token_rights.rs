use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::json;

fn token_headers(app: &crate::App, scopes: &str) -> HeaderMap {
    let t = "test-token-0123456789";
    app.db.exec("INSERT INTO api_tokens(name,hash,prefix,scopes,created,last_used,expires) VALUES('t',?1,'test',?2,0,0,?3)", &[&crate::util::sha256_hex(t), &scopes, &(crate::util::now() + 3600)]).unwrap();
    let mut h = HeaderMap::new();
    h.insert(
        axum::http::header::AUTHORIZATION,
        format!("Bearer {}", t).parse().unwrap(),
    );
    h
}

/// A user is made only with known protocols and servers, a bulk name taken half way makes nobody, a
/// negative number of days is refused; an old default list with a name no longer known still works
#[tokio::test]
async fn new_users_take_only_known_names() {
    let app = crate::test_app();
    let h = token_headers(&app, "users:write");
    let call = |b: serde_json::Value| {
        let (a, h) = (app.clone(), h.clone());
        async move { super::users_create(State(a), h, Json(b)).await.status() }
    };
    assert_eq!(
        call(json!({"username": "alice1", "protocols": ["wg", "nope"]})).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(json!({"username": "alice2", "nodes": ["ghost"]})).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(json!({"username": "alice3", "days": -3})).await,
        StatusCode::BAD_REQUEST
    );
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode) VALUES('n1','DE','https://a','','t','panel')", &[]).unwrap();
    assert_eq!(
        call(json!({"username": "alice4", "nodes": ["n1"], "protocols": "wg,wg,awg"})).await,
        StatusCode::OK
    );
    assert_eq!(
        app.db
            .users()
            .iter()
            .find(|u| u.username == "alice4")
            .unwrap()
            .protocols,
        "wg,awg"
    );
    assert_eq!(
        call(json!({"username": "bob", "count": 3})).await,
        StatusCode::OK
    );
    // bob1 … bob3 exist: «bob» again stops before making anyone
    let before = app.db.users().len();
    assert_eq!(
        call(json!({"username": "bob", "count": 5})).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(app.db.users().len(), before);
    // 3.70: the old default list never decides the cores of a new user; the default tier does
    app.db.set("default_protocols", "wg,ovpn,hy2");
    assert_eq!(call(json!({"username": "carol1"})).await, StatusCode::OK);
    assert_eq!(
        app.db
            .users()
            .iter()
            .find(|u| u.username == "carol1")
            .unwrap()
            .protocols,
        "xray,hy2,awg,wg"
    );
    assert!(app
        .db
        .users()
        .iter()
        .all(|u| !u.username.starts_with("alice") || u.username == "alice4"));
    // a server whose VPN serves nobody is left out of a user's list; a list of only such servers is refused
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,enabled) VALUES('r1','IR','https://b','','t','panel',0)", &[]).unwrap();
    assert_eq!(
        call(json!({"username": "dave1", "nodes": ["r1", "n1"]})).await,
        StatusCode::OK
    );
    assert_eq!(
        app.db
            .users()
            .iter()
            .find(|u| u.username == "dave1")
            .unwrap()
            .nodes,
        "n1"
    );
    assert_eq!(
        call(json!({"username": "dave2", "nodes": ["r1"]})).await,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn an_api_token_cannot_change_the_update_source_or_the_bot_admins() {
    let app = crate::test_app();
    let h = token_headers(&app, "settings");
    // an invalid repo: even if the check were missing nothing would be written to /etc/kanki/repo
    let r = super::settings_put(
        State(app.clone()),
        h.clone(),
        Json(json!({"update_repo": "not a repo"})),
    )
    .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = crate::admin::bot_put_for_test(app.clone(), h.clone(), json!({"admins": "123"})).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(app.db.get("bot_admins"), "");
    // using a token marks it as used
    app.db
        .exec("UPDATE api_tokens SET last_used=0", &[])
        .unwrap();
    assert!(crate::auth::identify(&app, &h).is_some());
    let used: i64 = app.db.with(|c| {
        c.query_row("SELECT last_used FROM api_tokens", [], |r| r.get(0))
            .unwrap()
    });
    assert!(used > 0);
}

#[test]
fn the_join_token_is_taken_once_and_given_back_on_failure() {
    let app = crate::test_app();
    const T: &str = "join-token-of-one-server-0123456789";
    crate::agents::save_servers(
        &app,
        &[crate::agents::TServer {
            id: "s-de".into(),
            name: "DE".into(),
            join: T.into(),
            join_exp: crate::util::now() + 3600,
            ..Default::default()
        }],
    );
    let c = super::JoinClaim::take(&app, T).unwrap();
    // a second registration at the same time is refused
    assert!(super::JoinClaim::take(&app, T).is_none());
    drop(c);
    // failed (not used): the installer can run the same command again
    let mut c = super::JoinClaim::take(&app, T).unwrap();
    c.used = true;
    drop(c);
    assert!(super::JoinClaim::take(&app, T).is_none());
}
