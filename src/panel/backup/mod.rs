//! Backup & restore: an authenticated archive (3.69: AES-256-GCM + PBKDF2, `bkcrypt`; the old openssl AES-CBC
//! files are still read) with the database, server keys/configs and certificates; scheduled Telegram backups.
use crate::api::err;
use crate::guard;
use crate::util::{now, rand_token, stamp, write_private_bytes};
use crate::App;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::process::Command;
use std::sync::Arc;

mod archive;
mod restore;
#[cfg(test)]
mod tests;
mod web;

pub use archive::*;
pub use restore::*;
use web::*;

type St = State<Arc<App>>;

/// Creates a directory only the owner can enter. Backups hold password hashes, API keys and the
/// private keys of the VPN servers, so nothing of them may sit in a folder others can list.
fn private_dir(path: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| e.to_string())
}

/// The data folder of kanki.env, for the installer's commands that run without the panel's `App`
fn env_data_dir() -> String {
    crate::util::load_env(crate::ENV_PATH)
        .get("DATA_DIR")
        .cloned()
        .unwrap_or_else(|| "/var/lib/kanki".into())
}

/// 3.68: backup and restore work inside `<data>/tmp` (0700), never the shared /tmp
fn work_dir(data: &str) -> String {
    let d = format!("{}/tmp", data);
    if let Err(e) = crate::util::private_dir(&d) {
        eprintln!(
            "backup: {} could not be made ({}); using the system temp folder",
            d, e
        );
        return std::env::temp_dir().to_string_lossy().to_string();
    }
    d
}

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/api/backup", get(backup_legacy).post(backup_download))
        // a backup file can be big; only a signed-in admin gets that far (see auth::middleware)
        .route(
            "/api/restore",
            post(restore_upload).layer(DefaultBodyLimit::max(128 * 1024 * 1024)),
        )
        .route("/api/restore/check", get(restore_check))
        .route("/api/tgbackup", get(tgb_get).put(tgb_put))
        .route("/api/tgbackup/reveal", post(tgb_reveal))
        .route("/api/tgbackup/send", post(tgb_send))
        .route("/api/db/clean", post(db_clean))
}

/// Keeps the database small and tidy: drops old login / audit rows, expired sessions and
/// abandoned unpaid orders, then compacts the file. Users, plans and paid orders are untouched.
pub fn clean_db(app: &App) -> Value {
    let t = now();
    let month = t - 30 * 86400;
    let week = t - 7 * 86400;
    let n = |sql: &str, p: i64| match app.db.exec(sql, &[&p]) {
        Ok(x) => x as i64,
        Err(e) => {
            eprintln!("cleanup: {}: {}", sql, e);
            0
        }
    };
    let logins = n("DELETE FROM login_log WHERE ts<?1", month);
    let audit = n("DELETE FROM audit WHERE ts<?1", month);
    let sessions = n("DELETE FROM sessions WHERE expires<?1", t);
    // only orders that are over: a pending receipt still waits for the admin, an error for a look
    let orders = n("DELETE FROM orders WHERE status IN ('waiting','rejected','expired','failed') AND created<?1", week);
    // free trials that ended some days ago (the bot removes them; this also covers a paused bot)
    let trials = app.db.finished_trials(crate::db::TRIAL_KEEP_SECS);
    for u in &trials {
        if let Err(e) = crate::api::delete_user(app, u.id) {
            eprintln!("cleanup: finished trial {} not removed: {}", u.id, e);
        }
    }
    // peers of users that no longer exist
    let peers = match app.db.exec(
        "DELETE FROM peers WHERE user_id NOT IN (SELECT id FROM users)",
        &[],
    ) {
        Ok(x) => x as i64,
        Err(e) => {
            eprintln!("cleanup: peers of removed users: {}", e);
            0
        }
    };
    // the copy from before the update to 4.4, once two weeks went well
    let copy = std::path::PathBuf::from(crate::db::before_lean(&db_path(app)));
    let old = std::fs::metadata(&copy)
        .and_then(|m| m.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|x| x.as_secs() > 14 * 86_400));
    if old {
        crate::sys::remove(&copy);
    }
    let before = std::fs::metadata(db_path(app))
        .map(|m| m.len())
        .unwrap_or(0);
    if let Err(e) = app
        .db
        .with(|c| c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA optimize;"))
    {
        eprintln!("cleanup: the database was not compacted: {}", e);
    }
    let after = std::fs::metadata(db_path(app))
        .map(|m| m.len())
        .unwrap_or(0);
    app.db.set("db_cleaned", &t.to_string());
    json!({"trials": trials.len(), "logins": logins, "audit": audit, "sessions": sessions, "orders": orders, "peers": peers, "before": before, "after": after})
}

fn db_path(app: &App) -> String {
    format!("{}/kanki.db", app.data_dir())
}

/// The panel's own backup passphrase; made once (random) so a backup is never plain. 3.69: kept outside the
/// database (`bkcrypt::pass_file`, 0600); the one a panel from before kept in the settings moves there once (the
/// same value, so the backups made with it still open) and leaves the database. "" only when the file cannot be
/// read or written: then no backup is made.
pub fn backup_pass(app: &App) -> String {
    match backup_pass_res(app) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("backup: the passphrase file: {}", e);
            String::new()
        }
    }
}

static PASS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn backup_pass_res(app: &App) -> Result<String, String> {
    let _g = PASS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let file = crate::bkcrypt::pass_file(&app.env);
    let old = app.db.get("tgb_pass");
    if let Some(p) = crate::bkcrypt::read_pass(&file)? {
        if !old.is_empty() {
            app.db.set("tgb_pass", "");
        }
        return Ok(p);
    }
    let p = if old.is_empty() {
        rand_token(32)
    } else {
        old.clone()
    };
    crate::bkcrypt::write_pass(&file, &p)?;
    if !old.is_empty() {
        app.db.set("tgb_pass", "");
        eprintln!(
            "backup: the backup passphrase moved out of the database into {}",
            file
        );
    }
    Ok(p)
}

/// The admin chose a new passphrase (checked: 12 characters and more)
fn set_backup_pass(app: &App, p: &str) -> Result<(), String> {
    crate::bkcrypt::check_new_pass(p)?;
    let _g = PASS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    crate::bkcrypt::write_pass(&crate::bkcrypt::pass_file(&app.env), p)?;
    app.db.set("tgb_pass", "");
    Ok(())
}

// ---------------------------------------------------------------- the daily backup (sent by the report bot, monitor.rs)

/// What came of the last backup, for the Backup page and the panel's events
pub fn record(app: &App, r: &Result<(), String>) {
    app.db.set("tgb_last", &now().to_string());
    app.db.set(
        "tgb_status",
        &match r {
            Ok(_) => "ok".to_string(),
            Err(e) => format!("error: {}", e),
        },
    );
}
