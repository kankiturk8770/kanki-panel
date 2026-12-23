use super::*;

fn session(app: &App) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(
        axum::http::header::AUTHORIZATION,
        format!("Bearer {}", crate::auth::test_session(app))
            .parse()
            .unwrap(),
    );
    h.insert("x-forwarded-for", "203.0.113.73".parse().unwrap());
    h
}

/// bad admin ids are refused with nothing written; the panel restarts only when a setting changed
#[tokio::test]
async fn the_bot_settings_are_checked_whole_and_restart_only_on_a_change() {
    let app = crate::test_app();
    let h = session(&app);
    for bad in ["12,abc", "-5", "1;2", "0"] {
        let r = bot_put(
            State(app.clone()),
            h.clone(),
            Json(json!({ "admins": bad, "mon_admins": "7" })),
        )
        .await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{}", bad);
        assert_eq!(
            (app.db.get("bot_admins"), app.db.get("mon_admins")),
            (String::new(), String::new())
        );
    }
    let r = bot_put(
        State(app.clone()),
        h.clone(),
        Json(json!({ "token": "not a token/../x" })),
    )
    .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let before = RESTARTS.load(std::sync::atomic::Ordering::SeqCst);
    let r = bot_put(
        State(app.clone()),
        h.clone(),
        Json(json!({ "admins": " 11, 22 " })),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(app.db.get("bot_admins"), "11,22");
    let after_change = RESTARTS.load(std::sync::atomic::Ordering::SeqCst);
    assert!(after_change > before);
    let r = bot_put(
        State(app.clone()),
        h.clone(),
        Json(json!({ "admins": "11,22" })),
    )
    .await;
    let v: Value =
        serde_json::from_slice(&axum::body::to_bytes(r.into_body(), 1 << 16).await.unwrap())
            .unwrap();
    assert_eq!(v["restarted"], json!(false));
    assert!(valid_bot_token("123456:ABCdefGHIjklMNOpqrSTUvwxYZ_-0123"));
    assert!(
        !valid_bot_token("123456:short")
            && !valid_bot_token("abc:ABCdefGHIjklMNOpqrSTUvwxYZ")
            && !valid_bot_token("1:ABCdefGHIjklMNOpqrSTUvwx/../")
    );
}

/// removing the bot is a login's action, never an API token's
#[tokio::test]
async fn an_api_token_cannot_remove_the_bot() {
    let app = crate::test_app();
    app.db
        .set("bot_token", "123456:ABCdefGHIjklMNOpqrSTUvwxYZ_-0123");
    let t = "bot-del-token-0123456789";
    app.db.exec("INSERT INTO api_tokens(name,hash,prefix,scopes,created,last_used,expires) VALUES('t',?1,'test','settings',0,0,?2)", &[&crate::util::sha256_hex(t), &(crate::util::now() + 3600)]).unwrap();
    let mut h = HeaderMap::new();
    h.insert(
        axum::http::header::AUTHORIZATION,
        format!("Bearer {}", t).parse().unwrap(),
    );
    let r = bot_delete(State(app.clone()), h).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!crate::bot::bot_token(&app).is_empty());
    let r = bot_delete(State(app.clone()), session(&app)).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(crate::bot::bot_token(&app).is_empty());
}
