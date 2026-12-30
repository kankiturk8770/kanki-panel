//! The list of accounts is what each account's own answer says, read once for all of them
use super::super::*;

fn accounts() -> Arc<App> {
    let app = crate::test_app();
    let make = |name: &str, protos: &str, notes: &str| {
        app.db
            .create_user(name, 10.0, 30, 2, protos, "", notes, 7)
            .unwrap()
            .id
    };
    let many = make("many", "wg,xray", "");
    let same = make("same", "hy2", "");
    make("none", "wg", "");
    let app_only = make("apponly", "awg", "");
    let trial = make("try", "xray", "trial");
    let device = |uid: i64, id: String, seen: i64| {
        app.db
            .exec(
                "INSERT INTO devices(user_id,id,bound,kind,app,ip,first_seen,last_seen) VALUES(?1,?2,1,'pc','Kanki Windows','203.0.113.7',5,?3)",
                &[&uid, &id, &seen],
            )
            .unwrap();
    };
    // more than are shown, in no order; and some seen in the same second
    for i in 0..60 {
        device(many, format!("d{:02}", i * 7 % 60), 1_000 + i * 13 % 60);
    }
    for id in ["b", "c", "a"] {
        device(same, id.to_string(), 77);
    }
    device(trial, "t".into(), 5);
    app.db.set(
        "after_limit",
        &json!({
            many.to_string(): { "src": { "DE · wg": 7_000 }, "last": 9 },
            app_only.to_string(): { "src": { "TR · hy2": 1, "DE · xray": 2 }, "last": 8 },
            "9999": { "src": {}, "last": 1 },
        })
        .to_string(),
    );
    app
}

#[tokio::test]
async fn the_list_is_each_accounts_own_json() {
    let app = accounts();
    let mut us = app.db.users();
    let ctx = UserViewCtx::of_all(&app);
    for u in &us {
        assert_eq!(
            user_json_with(&app, u, &ctx).to_string(),
            user_json(&app, u).to_string(),
            "{}",
            u.username
        );
    }
    us.retain(|u| !is_trial(u));
    assert_eq!(us.len(), 4);
    // the bytes of the answer
    let mut h = HeaderMap::new();
    let bearer = format!("Bearer {}", crate::auth::test_session(&app));
    h.insert("authorization", bearer.parse().unwrap());
    let r = users_list(State(app.clone()), h).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.headers()[header::CONTENT_TYPE], "application/json");
    let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
    let each: Vec<String> = us.iter().map(|u| user_json(&app, u).to_string()).collect();
    assert_eq!(body, format!("[{}]", each.join(",")).as_bytes());

    // and what is in it
    let all: Vec<Value> = serde_json::from_slice(&body).unwrap();
    let of = |name: &str| all.iter().find(|v| v["username"] == name).unwrap().clone();
    let ids = |v: &Value| -> Vec<String> {
        let d = v["devices"].as_array().unwrap();
        d.iter().map(|d| d["id"].as_str().unwrap().into()).collect()
    };
    let many = of("many");
    let seen: Vec<i64> = many["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["last"].as_i64().unwrap())
        .collect();
    assert_eq!(
        seen,
        (1_010..1_060).rev().collect::<Vec<_>>(),
        "the newest 50"
    );
    assert_eq!(many["after_limit"]["src"]["DE · wg"], 7_000);
    let link = format!("{}/sub/h/", sub_origin(&app));
    assert!(many["link"].as_str().unwrap().starts_with(&link));
    assert_eq!(ids(&of("same")), ["a", "b", "c"]);
    assert!(of("same")["after_limit"].is_null());
    assert_eq!(of("none")["devices"], json!([]));
    assert_eq!(of("apponly")["after_limit"]["last"], 8);
}

/// Several at once (made together, changed together) are read once too; one alone by itself
#[test]
fn some_accounts_are_what_each_is() {
    let app = accounts();
    let us = app.db.users();
    let each: Vec<Value> = us.iter().map(|u| user_json(&app, u)).collect();
    assert_eq!(users_json(&app, &us), each);
    assert_eq!(users_json(&app, &us[..1]), each[..1]);
    assert!(users_json(&app, &[]).is_empty());
}
