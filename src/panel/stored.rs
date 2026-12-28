//! The big settings (the servers, Xray, the subscription relay, the tunnels' controller, the cores switched off) are one
//! JSON value each. One that is there and cannot be read would look like «no server», «no Xray»: the panel does not start
//! on it. After an update the program goes back to the previous version by itself then (`selfup`).
use crate::App;

/// Every big setting can be read; the Err names the one that cannot
pub fn check(app: &App) -> Result<(), String> {
    crate::agents::read_servers(app)?;
    crate::xray::panel::read(app)?;
    crate::subiran::read(app)?;
    crate::tunnelapi::client::read(app)?;
    crate::cores::read(app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use serde_json::{json, Value};
    use tower::ServiceExt;

    async fn send(
        app: &std::sync::Arc<crate::App>,
        method: &str,
        path: &str,
        body: Value,
    ) -> (StatusCode, Value) {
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

    fn server(app: &crate::App, id: &str) {
        crate::agents::save_servers(
            app,
            &[crate::agents::TServer {
                id: id.into(),
                name: "ST".into(),
                token: "tok-0123456789".into(),
                ..Default::default()
            }],
        );
    }

    /// A setting that is there and cannot be read stops the start, and nothing that is saved meanwhile replaces it
    #[test]
    fn a_setting_that_cannot_be_read_is_never_taken_for_an_empty_one() {
        for k in [
            "tun_servers",
            "xray_cfg",
            "sub_iran",
            "tunnel_api",
            "core_off",
        ] {
            let app = crate::test_app();
            assert_eq!(super::check(&app), Ok(()), "nothing stored yet");
            crate::xray::panel::settings(&app); // makes the first settings
            assert_eq!(super::check(&app), Ok(()), "a panel that ran once");
            app.db.set(k, "{\"cut");
            let e = super::check(&app).unwrap_err();
            assert!(e.contains(k), "{}", e);
            // the panel's own writers
            crate::agents::save_servers(&app, &[Default::default()]);
            let _ = crate::xray::panel::settings(&app);
            crate::xray::panel::set_address(&app, "local", "a.example.com");
            crate::cores::set(&app, "local", "wg", true).unwrap();
            crate::tunnelapi::client::save(
                &app,
                &serde_json::from_value(
                    json!({"url": "https://c.example.com:7443", "key": "k".repeat(40), "pin": "a".repeat(64)}),
                )
                .unwrap(),
            )
            .unwrap();
            assert_eq!(app.db.get(k), "{\"cut", "{} was replaced", k);
        }
    }
    /// What a server should run cannot be read: it is told nothing. «off» made it remove its Xray and its listener
    #[tokio::test]
    async fn a_server_is_not_told_to_stop_what_cannot_be_read() {
        for k in ["xray_cfg", "sub_iran"] {
            let app = crate::test_app();
            server(&app, "st1");
            let report = json!({"id": "st1", "token": "tok-0123456789", "version": "4.6.1"});
            let (st, b) = send(&app, "POST", crate::agents::REPORT_PATH, report.clone()).await;
            assert_eq!((st, &b["xray"]["mode"]), (StatusCode::OK, &json!("off")));
            app.db.set(k, "{\"cut");
            let (st, b) = send(&app, "POST", crate::agents::REPORT_PATH, report).await;
            assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE, "{}", k);
            assert!(b["xray"].is_null() && b["subsrv"].is_null(), "{}", b);
        }
        // the traffic of the inbounds stays while the inbounds cannot be read
        let app = crate::test_app();
        app.db.set("xray_ibt", r#"{"i1":5}"#);
        app.db.set("xray_cfg", "{\"cut");
        assert!(crate::xray::panel::forget_inbound_totals(&app).is_empty());
        assert_eq!(app.db.get("xray_ibt"), r#"{"i1":5}"#);
    }

    /// The database cannot be written: a sign-in or an API key that still works is never said to be ended
    #[tokio::test]
    async fn what_was_not_ended_is_not_called_done() {
        let app = crate::test_app();
        let (st, _) = send(&app, "DELETE", "/api/security/sessions/none", Value::Null).await;
        assert_eq!(st, StatusCode::OK);
        app.db
            .with(|c| {
                c.execute_batch(
                    "CREATE TRIGGER t1 BEFORE DELETE ON sessions BEGIN SELECT RAISE(ABORT,'disk full'); END;
                     CREATE TRIGGER t2 BEFORE DELETE ON api_tokens BEGIN SELECT RAISE(ABORT,'disk full'); END;
                     INSERT INTO sessions(id,hash,username,ip,ua,created,last_seen,expires) VALUES('s9','h9','admin','','',0,0,0);
                     INSERT INTO api_tokens(id,name,hash,scopes,created,expires,last_used) VALUES(9,'k','h','',0,0,0);",
                )
            })
            .unwrap();
        for (method, path) in [
            ("DELETE", "/api/security/sessions/s9"),
            ("POST", "/api/security/revoke-others"),
            ("DELETE", "/api/security/tokens/9"),
        ] {
            let (st, b) = send(&app, method, path, json!({})).await;
            assert_eq!(st, StatusCode::INTERNAL_SERVER_ERROR, "{} {}", path, b);
        }
    }

    /// A server someone broke into reports what it likes: only ports and plain texts of it reach the admin's page
    #[tokio::test]
    async fn a_firewall_report_brings_only_ports() {
        let app = crate::test_app();
        server(&app, "st2");
        let bad = r#"22/tcp"><img src=x onerror=alert(1)>"#;
        let fw = json!({
            "active": true, "ufw": "<b>", "owners": {"x": [bad]}, "guard": {"on": true, "note": "n".repeat(5000)},
            "ports": [["443/tcp", ["xray", 5]], [bad, ["x"]], ["20000:21000/udp", null], "x", [["1/tcp"]]],
            "unused": ["8080/tcp", bad, 7], "manual": ["9000/tcp ALLOW 192.0.2.4", null],
        });
        let report = json!({"id": "st2", "token": "tok-0123456789", "version": "4.6.2", "fw": fw});
        let (st, _) = send(&app, "POST", crate::agents::REPORT_PATH, report).await;
        assert_eq!(st, StatusCode::OK);
        let (_, b) = send(&app, "GET", "/api/firewall", Value::Null).await;
        let row = b["servers"]
            .as_array()
            .and_then(|l| l.iter().find(|s| s["id"] == "st2"))
            .unwrap();
        assert_eq!(
            row["ports"],
            json!([["443/tcp", ["xray"]], ["20000:21000/udp", []]])
        );
        assert_eq!(row["unused"], json!(["8080/tcp"]));
        assert_eq!(row["manual"], json!(["9000/tcp ALLOW 192.0.2.4"]));
        assert_eq!(
            (&row["on"], &row["active"], &row["installed"]),
            (&json!(true), &json!(true), &json!(false))
        );
    }
}
