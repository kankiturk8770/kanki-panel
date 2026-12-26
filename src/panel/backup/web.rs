//! The page of the backups
use super::*;

pub(super) async fn db_clean(State(app): St, h: HeaderMap) -> Response {
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    } // 3.68: a login session only, never an API token
      // VACUUM can take seconds on a big database: not on an async worker
    let a = app.clone();
    match tokio::task::spawn_blocking(move || clean_db(&a)).await {
        Ok(r) => Json(json!({"ok": true, "result": r})).into_response(),
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("the cleanup stopped: {}", e),
        ),
    }
}

pub(super) fn file_response(bytes: Vec<u8>, name: &str) -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", name),
            ),
        ],
        bytes,
    )
        .into_response()
}

/// Old API: it handed out the database (every secret opened) unencrypted. 3.69: gone; `POST /api/backup` gives
/// the sealed archive.
pub(super) async fn backup_legacy(State(app): St, h: HeaderMap) -> Response {
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    err(
        StatusCode::GONE,
        "the unencrypted backup is gone: POST /api/backup gives the encrypted one",
    )
}

pub(super) async fn backup_download(
    State(app): St,
    h: HeaderMap,
    Json(b): Json<Value>,
) -> Response {
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    } // 3.68: a login session only, never an API token
      // empty = the panel's own backup passphrase, so a download is never left unencrypted
    let mut pass = b["passphrase"].as_str().unwrap_or("").to_string();
    if pass.is_empty() {
        pass = match backup_pass_res(&app) {
            Ok(p) => p,
            Err(e) => {
                return err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("the backup passphrase: {}", e),
                )
            }
        };
    } else if let Err(e) = crate::bkcrypt::check_new_pass(&pass) {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    // the app install files go in too, unless asked not to (they can be big)
    let apps = b["apps"].as_bool().unwrap_or(true);
    let a = app.clone();
    match tokio::task::spawn_blocking(move || make_archive_with(&a, &pass, apps)).await {
        Ok(Ok((bytes, name))) => file_response(bytes, &name),
        Ok(Err(e)) => err(StatusCode::INTERNAL_SERVER_ERROR, &e),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "backup failed"),
    }
}

/// One restore at a time (two would race on `restore.db` and the server files)
pub(super) static RESTORING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The admin's password for a step-up sent with a binary body: base64 of its UTF-8 in `X-Current-Password`
pub(super) fn header_password(h: &HeaderMap) -> String {
    h.get("x-current-password")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| crate::util::b64decode(v.trim()))
        .and_then(|b| String::from_utf8(b).ok())
        .unwrap_or_default()
}

pub(super) async fn restore_upload(State(app): St, h: HeaderMap, body: Bytes) -> Response {
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    // a restore replaces every account, key and server file: the password again, as for the security settings
    if let Err(r) = crate::auth::step_up(&app, &h, &json!({ "current": header_password(&h) })).await
    {
        return r;
    }
    let Ok(_one) = RESTORING.try_lock() else {
        return err(StatusCode::CONFLICT, "a restore is already running");
    };
    let mut pass = h
        .get("x-passphrase")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if pass.is_empty() {
        pass = backup_pass(&app);
    }
    let full = h.get("x-full").and_then(|v| v.to_str().ok()) == Some("1");
    let a = app.clone();
    let data = body.to_vec();
    let here = app.db.get("my_ip");
    match tokio::task::spawn_blocking(move || restore(&a, &data, &pass, full)).await {
        Ok(Ok(r)) => {
            if full {
                // the old server's files are in place now: set them to this server, then restart
                let old = r.meta["ip"].as_str().unwrap_or("").to_string();
                // made on another server (this one's IP is unknown when it could not look it up: the
                // backup's IP is taken as the old server's; on the same server that only empties
                // addresses that are found again by themselves)
                let moved = if !old.is_empty() && old != here {
                    old
                } else {
                    String::new()
                };
                let fixed = tokio::task::spawn_blocking(move || {
                    if let Err(e) = mark_restored(&moved) {
                        eprintln!("restore: {}", e);
                    }
                    after_full_restore();
                })
                .await;
                if let Err(e) = fixed {
                    eprintln!(
                        "restore: the server files were not set to this server: {}",
                        e
                    );
                }
                tokio::spawn(async {
                    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
                    if let Err(e) = tokio::task::spawn_blocking(restart_services).await {
                        eprintln!("restore: the services were not restarted: {}", e);
                    }
                    crate::util::restart_me()
                });
            } else {
                crate::admin::restart_self();
            }
            Json(json!({"ok": true, "message": r.message, "meta": r.meta})).into_response()
        }
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, &e),
        Err(e) => {
            eprintln!("restore: stopped: {}", e);
            err(StatusCode::INTERNAL_SERVER_ERROR, "restore failed")
        }
    }
}

/// After a restore: whether every server and service came back (the Backup page shows it)
pub(super) async fn restore_check(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "backup");
    let list = crate::servers::list_json(&app);
    let mut servers = vec![];
    for s in list["servers"].as_array().into_iter().flatten() {
        let agent = &s["agent"];
        let node = &s["node"];
        servers.push(json!({
            "name": s["name"], "local": s["local"],
            "agent": if agent.is_null() { Value::Null } else { agent["online"].clone() },
            "vpn": if node.is_null() { Value::Null } else { node["online"].clone() },
            "vpn_on": node["enabled"].clone(),
        }));
    }
    let services = crate::admin::service_states();
    Json(json!({
        "restored_at": app.db.get("restored_at").parse::<i64>().unwrap_or(0),
        "moved_from": app.env.get("MOVED_FROM").cloned().unwrap_or_default(),
        "servers": servers, "services": services,
        "sub_domain": app.db.get("sub_domain"),
        // the old server's panel still runs the same bot (both answer customers, both post)
        "bot_conflict": now() - app.db.get("bot_conflict").parse::<i64>().unwrap_or(0) < 300,
    }))
    .into_response()
}

pub(super) async fn tgb_get(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "backup");
    let pass = backup_pass(&app);
    Json(json!({
        "on": app.db.on("backup_on"), "at": crate::monitor::daily_at(&app),
        // the one bot that sends it: without it nothing leaves the panel
        "bot": app.db.get("mon_username"), "bot_set": !crate::monitor::mon_token(&app).is_empty(), "bot_on": crate::monitor::on(),
        // 3.69: the passphrase itself never comes with a GET (`POST /api/tgbackup/reveal` with the password)
        "pass_set": !pass.is_empty(),
        "pass_weak": pass.chars().count() < crate::bkcrypt::PASS_MIN, "pass_min": crate::bkcrypt::PASS_MIN,
        "cleaned": app.db.get("db_cleaned").parse::<i64>().unwrap_or(0),
        "db_size": std::fs::metadata(db_path(&app)).map(|m| m.len()).unwrap_or(0),
        "last": app.db.get("tgb_last").parse::<i64>().unwrap_or(0), "status": app.db.get("tgb_status"),
    })).into_response()
}

/// { on?, at? "HH:MM" Tehran time, pass? + current (the admin's password) }
pub(super) async fn tgb_put(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "backup");
    // everything is checked before anything is written
    let pass = b["pass"].as_str().filter(|s| !s.is_empty());
    if pass.is_some_and(|p| p.chars().count() < crate::bkcrypt::PASS_MIN) {
        return err(
            StatusCode::BAD_REQUEST,
            &format!(
                "the backup passphrase needs at least {} characters",
                crate::bkcrypt::PASS_MIN
            ),
        );
    }
    let at = match b["at"].as_str() {
        Some(at) => match crate::monitor::minutes_of(at) {
            Some(m) => Some(format!("{:02}:{:02}", m / 60, m % 60)),
            None => return err(StatusCode::BAD_REQUEST, "time must look like 09:00"),
        },
        None => None,
    };
    // the key of every later backup: a login session and the password again
    if let Some(p) = pass {
        if let Err(r) = crate::auth::check_session(&app, &h) {
            return r;
        }
        if let Err(r) = crate::auth::step_up(&app, &h, &b).await {
            return r;
        }
        if let Err(e) = set_backup_pass(&app, p) {
            return err(StatusCode::BAD_REQUEST, &e);
        }
    }
    if let Some(on) = b["on"].as_bool() {
        app.db.set("backup_on", if on { "1" } else { "0" });
    }
    if let Some(at) = at {
        app.db.set("backup_at", &at);
    }
    Json(json!({"ok": true})).into_response()
}

/// The backup passphrase, shown once on purpose: a login session and the admin's password again (step-up)
pub(super) async fn tgb_reveal(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    if let Err(r) = crate::auth::step_up(&app, &h, &b).await {
        return r;
    }
    match backup_pass_res(&app) {
        Ok(p) => (
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({ "pass": p })),
        )
            .into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

pub(super) async fn tgb_send(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "backup");
    match crate::monitor::send_backup(&app).await {
        Ok(_) => Json(json!({"ok": true})).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, &e),
    }
}
