use axum::http::{Method, Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

async fn call(
    app: &std::sync::Arc<crate::App>,
    auth: &str,
    m: Method,
    uri: &str,
    body: Value,
) -> (StatusCode, Value) {
    let r = Request::builder()
        .method(m)
        .uri(uri)
        .header("authorization", format!("Bearer {}", auth))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "203.0.113.60")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let res = crate::api::master_router(app.clone())
        .oneshot(r)
        .await
        .unwrap();
    let st = res.status();
    let b = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

/// The backup passphrase: moved out of the database, never in a GET, shown only with the password again, and a
/// new one has 12 characters at least. The old plain database download is gone.
#[tokio::test]
async fn the_backup_passphrase_stays_out_of_the_database_and_out_of_gets() {
    let app = crate::test_app();
    app.db.set("admin_user", "admin");
    app.db.set(
        "admin_pass",
        &crate::util::hash_password("the-right-password"),
    );
    // a panel from before kept it in the settings: it moves to the file, the same value
    app.db.set("tgb_pass", "old-pass-from-before");
    let t = crate::auth::test_session(&app);
    let (st, v) = call(&app, &t, Method::GET, "/api/tgbackup", Value::Null).await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        v.get("pass").is_none() && v["pass_set"] == json!(true),
        "{}",
        v
    );
    assert_eq!(app.db.get("tgb_pass"), "");
    let file = crate::bkcrypt::pass_file(&app.env);
    assert_eq!(
        crate::bkcrypt::read_pass(&file).unwrap().as_deref(),
        Some("old-pass-from-before")
    );
    // shown only with the password
    assert_eq!(
        call(&app, &t, Method::POST, "/api/tgbackup/reveal", json!({}))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &app,
            &t,
            Method::POST,
            "/api/tgbackup/reveal",
            json!({"current": "wrong-password"})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (st, v) = call(
        &app,
        &t,
        Method::POST,
        "/api/tgbackup/reveal",
        json!({"current": "the-right-password"}),
    )
    .await;
    assert_eq!(
        (st, v["pass"].as_str()),
        (StatusCode::OK, Some("old-pass-from-before"))
    );
    // a stranger gets nothing
    assert_eq!(
        call(
            &app,
            "not-a-session",
            Method::POST,
            "/api/tgbackup/reveal",
            json!({"current": "the-right-password"})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    // a new one: 12 characters and the password again
    assert_eq!(
        call(
            &app,
            &t,
            Method::PUT,
            "/api/tgbackup",
            json!({"pass": "a-new-long-pass", "current": "wrong-password"})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &app,
            &t,
            Method::PUT,
            "/api/tgbackup",
            json!({"pass": "short-pass", "current": "the-right-password"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            &app,
            &t,
            Method::PUT,
            "/api/tgbackup",
            json!({"pass": "a-new-long-pass", "current": "the-right-password"})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        crate::bkcrypt::read_pass(&file).unwrap().as_deref(),
        Some("a-new-long-pass")
    );
    assert_eq!(app.db.get("tgb_pass"), "");
    // the unencrypted database download is gone
    assert_eq!(
        call(&app, &t, Method::GET, "/api/backup", Value::Null)
            .await
            .0,
        StatusCode::GONE
    );
    // a download with a passphrase of its own needs 12 characters too
    assert_eq!(
        call(
            &app,
            &t,
            Method::POST,
            "/api/backup",
            json!({"passphrase": "short"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
}
