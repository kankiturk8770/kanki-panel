//! Per-user traffic from Xray reports: idempotent (run id + running totals as checkpoint), one transaction per report.
use crate::util::now;
use crate::App;
use serde_json::{json, Value};
use std::sync::Mutex;

/// Add the bytes a server counted since its last report to each user's traffic. `st` has the run id of
/// the counting process and its running totals: { "run": "...", "users": { "<id>": [bytes, ...] } }.
/// 3.85: one report at a time (two reports of one server must not read the same cursor),
/// and every user's bytes and the new cursor are written in one transaction: all of them or none (a failure half
/// way counted the first users again with the next report)
pub fn count_usage(app: &App, key: &str, st: &Value) {
    static L: Mutex<()> = Mutex::new(());
    let _one = L.lock().unwrap_or_else(|e| e.into_inner());
    let Some(run) = st["run"].as_str() else {
        return;
    };
    let Some(users) = st["users"].as_object() else {
        return;
    };
    let prev: Value = serde_json::from_str(&app.db.get(key)).unwrap_or(json!({}));
    let same = prev["run"].as_str() == Some(run);
    let mut cur = serde_json::Map::new();
    let mut changed = !same;
    let mut adds: Vec<(i64, i64)> = vec![];
    for (uid, v) in users {
        let bytes = v[0].as_i64().unwrap_or(0).max(0);
        let before = if same {
            prev["users"][uid].as_i64().unwrap_or(0)
        } else {
            0
        };
        let delta = if bytes >= before {
            bytes - before
        } else {
            bytes
        };
        cur.insert(uid.clone(), json!(bytes));
        if delta > 0 {
            changed = true;
            if let Ok(id) = uid.parse::<i64>() {
                adds.push((id, delta));
            }
        }
    }
    if !changed {
        return;
    }
    let cursor = json!({ "run": run, "users": cur }).to_string();
    let t = now();
    let written = app.db.immediate(|c| {
        for (id, delta) in &adds {
            c.execute(
                "UPDATE users SET used_bytes=used_bytes+?1, last_seen=?2 WHERE id=?3",
                rusqlite::params![delta, t, id],
            )
            .map_err(|e| e.to_string())?;
        }
        c.execute(
            "INSERT INTO settings(k,v) VALUES(?1,?2) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
            rusqlite::params![key, cursor],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    });
    if let Err(e) = written {
        eprintln!(
            "traffic of {}: not counted (the next report counts it): {}",
            key, e
        );
        return;
    }
    // bytes used past a limit are told about once they are counted
    for (id, delta) in adds {
        if let Some(u) = app.db.user(id).filter(|u| !u.active()) {
            // «xray_prev_<server>» → «<server> · xray»
            let src = key.splitn(3, '_').collect::<Vec<_>>();
            let src = if src.len() == 3 {
                format!(
                    "{} · {}",
                    crate::tunnel::panel::server_names(app)
                        .get(src[2])
                        .cloned()
                        .unwrap_or_else(|| src[2].to_string()),
                    src[0]
                )
            } else {
                key.to_string()
            };
            crate::sync::note_after_limit(app, &u, &src, delta);
        }
    }
}
