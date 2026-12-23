use super::*;

fn tmpdir() -> String {
    let d = std::env::temp_dir().join(format!("kanki-rsafe-{}", rand_token(8)));
    std::fs::create_dir_all(&d).unwrap();
    d.to_string_lossy().to_string()
}

/// a damaged database is refused before anything is written; a good one comes out 0600, unfrozen, one file
#[test]
fn the_database_is_checked_whole_and_made_ready_first() {
    use std::os::unix::fs::PermissionsExt;
    let d = tmpdir();
    let bad = format!("{}/bad.db", d);
    std::fs::write(&bad, b"SQLite format 3\0this is not a database at all, only its header and junk ......................................").unwrap();
    let tmp = format!("{}/restore.db", d);
    assert!(prepare_db(&bad, &tmp).is_err());
    assert!(
        !std::path::Path::new(&tmp).exists(),
        "nothing written for a damaged backup"
    );
    let good = format!("{}/good.db", d);
    {
        let db = crate::db::Db::open(&good);
        db.set("mig_frozen", "1");
        db.set("mig_pass", "x");
        db.set("panel_name", "Kept");
    }
    prepare_db(&good, &tmp).unwrap();
    assert_eq!(
        std::fs::metadata(&tmp).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(!std::path::Path::new(&format!("{}-wal", tmp)).exists());
    let c = rusqlite::Connection::open(&tmp).unwrap();
    let frozen: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM settings WHERE k IN ('mig_frozen','mig_pass')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let name: String = c
        .query_row("SELECT v FROM settings WHERE k='panel_name'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!((frozen, name.as_str()), (0, "Kept"));
    let mode: String = c
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "delete");
}

/// only an IP address from the backup's meta goes into kanki.env
#[test]
fn the_old_server_is_an_ip_or_nothing() {
    let d = tmpdir();
    let env = format!("{}/kanki.env", d);
    std::fs::write(&env, "DOMAIN=a.example.com\nMOVED_FROM=9.9.9.9\n").unwrap();
    mark_restored_in(&env, "1.2.3.4\nPANEL_BIND=0.0.0.0").unwrap();
    let t = std::fs::read_to_string(&env).unwrap();
    assert!(
        !t.contains("MOVED_FROM")
            && !t.contains("PANEL_BIND")
            && t.contains("RESTORED_AT=")
            && t.contains("DOMAIN=a.example.com")
    );
    mark_restored_in(&env, "5.6.7.8").unwrap();
    assert!(std::fs::read_to_string(&env)
        .unwrap()
        .contains("MOVED_FROM=5.6.7.8\n"));
}

/// a waiting file that is not a database is dropped; the live database stays
#[test]
fn a_waiting_restore_must_be_a_database() {
    let d = tmpdir();
    std::fs::write(format!("{}/kanki.db", d), b"live").unwrap();
    std::fs::write(format!("{}/{}", d, PENDING), b"SQLite format 2\0 not ours").unwrap();
    take_pending(&d);
    assert!(!std::path::Path::new(&format!("{}/{}", d, PENDING)).exists());
    assert_eq!(std::fs::read(format!("{}/kanki.db", d)).unwrap(), b"live");
    std::fs::write(format!("{}/{}", d, PENDING), b"SQLite format 3\0rest").unwrap();
    take_pending(&d);
    assert_eq!(
        std::fs::read(format!("{}/kanki.db", d)).unwrap(),
        b"SQLite format 3\0rest"
    );
}

/// a bad field changes nothing; where the backup goes cannot be set here at all (it is the report bot's owners)
#[tokio::test]
async fn the_daily_backup_has_a_time_and_no_other_target() {
    use tower::ServiceExt;
    let app = crate::test_app();
    let t = crate::auth::test_session(&app);
    let put = |b: Value| {
        let r = axum::http::Request::builder()
            .method("PUT")
            .uri("/api/tgbackup")
            .header("authorization", format!("Bearer {}", t))
            .header("content-type", "application/json")
            .header("x-forwarded-for", "203.0.113.74")
            .body(axum::body::Body::from(b.to_string()))
            .unwrap();
        crate::api::master_router(app.clone()).oneshot(r)
    };
    assert_eq!(crate::monitor::daily_at(&app), crate::monitor::DAILY_AT);
    assert_eq!(
        put(json!({ "at": "25:00", "on": false }))
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert!(app.db.on("backup_on"));
    assert_eq!(
            put(json!({ "at": "7:5", "on": false, "chat": "123456", "token": "123456:ABCdefGHIjklMNOpqrSTUvwxYZ_-0123" }))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
    assert_eq!(crate::monitor::daily_at(&app), "07:05");
    assert!(!app.db.on("backup_on"));
    assert_eq!(
        (app.db.get("tgb_chat"), app.db.get("tgb_token")),
        (String::new(), String::new())
    );
    // no report bot: a backup asked for now goes nowhere, and says so
    assert!(crate::monitor::send_backup(&app)
        .await
        .unwrap_err()
        .contains("report bot"));
}
