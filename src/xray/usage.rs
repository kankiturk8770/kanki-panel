//! Per-user traffic from Xray reports: idempotent (run id + running totals as checkpoint), one transaction per report.
use crate::counted::{moved, Counted};
use crate::util::now;
use crate::App;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Mutex;

/// One process's counters in a report: { "run": "...", "users": { "<id>": [bytes, ...] } }
fn read(st: &Value) -> Option<Counted> {
    Some(Counted {
        run: st["run"].as_str()?.to_string(),
        users: st["users"]
            .as_object()?
            .iter()
            .map(|(id, v)| (id.clone(), v[0].as_i64().unwrap_or(0)))
            .collect(),
    })
}

/// Accounts whose number a server may still know from a deleted one: number → when it was given, and the servers (their
/// cursors) that have reported since. 4.3: a server that was away while an account was deleted counted its last traffic
/// for whoever got the number next.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Fresh(std::collections::BTreeMap<String, Given>);

#[derive(serde::Serialize, serde::Deserialize, Default)]
#[serde(default)]
struct Given {
    t: i64,
    seen: Vec<String>,
}

/// A server that has been away for longer is as good as gone
const FRESH_FOR: i64 = 30 * 86_400;

impl Fresh {
    fn load(app: &App) -> Fresh {
        match app.db.get("fresh_numbers") {
            v if v.is_empty() => Fresh::default(),
            v => serde_json::from_str(&v).unwrap_or_else(|e| {
                eprintln!("traffic: the numbers given lately do not read: {}", e);
                Fresh::default()
            }),
        }
    }

    /// The numbers this server (its cursor `key`) reports for the first time
    fn first_report(&mut self, key: &str) -> Vec<String> {
        self.0
            .iter_mut()
            .filter(|(_, g)| !g.seen.iter().any(|k| k == key))
            .map(|(id, g)| {
                g.seen.push(key.to_string());
                id.clone()
            })
            .collect()
    }

    /// Kept with the cursor; a number every server has reported since needs nothing any more
    fn save(&self, c: &rusqlite::Connection, key: &str, named: &[String]) -> Result<(), String> {
        if named.is_empty() {
            return Ok(());
        }
        let e = |e: rusqlite::Error| e.to_string();
        let mut st = c
            .prepare("SELECT k FROM settings WHERE k LIKE 'xray\\_prev\\_%' ESCAPE '\\'")
            .map_err(e)?;
        let servers: Vec<String> = st
            .query_map([], |r| r.get(0))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?;
        // one statement per number: an account made meanwhile stays in the list
        for id in named {
            let Some(g) = self.0.get(id) else { continue };
            let done =
                now() - g.t > FRESH_FOR || servers.iter().all(|s| s == key || g.seen.contains(s));
            let left = if done {
                None
            } else {
                Some(serde_json::to_string(g).map_err(|e| e.to_string())?)
            };
            c.execute(
                "UPDATE settings SET v=CASE WHEN ?2 IS NULL THEN json_remove(v,'$.\"'||?1||'\"') ELSE json_set(v,'$.\"'||?1||'\"',json(?2)) END WHERE k='fresh_numbers'",
                rusqlite::params![id, left],
            )
            .map_err(e)?;
        }
        Ok(())
    }
}

/// Adds what a server's Xray counted since its last report to each user's traffic: the rest of the process before (when
/// the cursor still stands in it), then the one that runs. One report at a time (3.85: two reports of one server must not
/// read the same cursor); every user's bytes and the new cursor are written in one transaction, all of them or none.
/// The users whose traffic was counted, and who were «seen» with it.
pub fn count_report(app: &App, key: &str, st: &Value) -> HashSet<i64> {
    static L: Mutex<()> = Mutex::new(());
    let _one = L.lock().unwrap_or_else(|e| e.into_inner());
    let Some(cur) = read(st) else {
        return HashSet::new();
    };
    let prev = crate::counted::cursor(app, key);
    let mut new = prev
        .as_ref()
        .map_or_else(Vec::new, |p| moved(p, read(&st["before"]).as_ref(), &cur));
    // accounts made since this server's last report: what it has counted by their number until now is not theirs
    let mut fresh = Fresh::load(app);
    let named = fresh.first_report(key);
    new.retain(|(id, _)| !named.contains(id));
    let adds: Vec<(i64, i64)> = new
        .into_iter()
        .filter_map(|(id, b)| Some((id.parse().ok()?, b)))
        .collect();
    if adds.is_empty() && named.is_empty() && prev.is_some_and(|p| p.run == cur.run) {
        return HashSet::new();
    }
    let cursor = match serde_json::to_string(&cur) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("traffic of {}: {}", key, e);
            return HashSet::new();
        }
    };
    let t = now();
    let written = app.db.immediate(|c| {
        for (id, delta) in &adds {
            c.execute(
                "UPDATE users SET used_bytes=MIN(used_bytes+?1, 9223372036854775807), last_seen=?2 WHERE id=?3",
                rusqlite::params![delta, t, id],
            )
            .map_err(|e| e.to_string())?;
        }
        c.execute(
            "INSERT INTO settings(k,v) VALUES(?1,?2) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
            rusqlite::params![key, cursor],
        )
        .map_err(|e| e.to_string())?;
        fresh.save(c, key, &named)
    });
    if let Err(e) = written {
        eprintln!(
            "traffic of {}: not counted (the next report counts it): {}",
            key, e
        );
        return HashSet::new();
    }
    let counted = adds.iter().map(|(id, _)| *id).collect();
    // bytes used past a limit are told about once they are counted
    for (id, delta) in adds {
        if let Some(u) = app.db.user(id).filter(|u| !u.active()) {
            // «xray_prev_<server>» → «<server> · xray»
            let src = key.splitn(3, '_').collect::<Vec<_>>();
            let src = if src.len() == 3 {
                format!(
                    "{} · {}",
                    crate::agents::server_names(app)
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
    counted
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_server_that_was_away_never_counts_a_deleted_account_for_the_next_one() {
        let app = crate::test_app();
        let new = |n: &str| {
            let u = app.db.create_user(n, 50.0, 30, 1, "xray", "", "", 0);
            u.unwrap().id
        };
        let report = |server: &str, id: i64, b: i64| {
            let st = json!({ "run": server, "users": { id.to_string(): [b] } });
            crate::xray::usage::count_report(&app, &format!("xray_prev_{}", server), &st);
            app.db.user(id).unwrap().used_bytes
        };
        let old = new("old");
        assert_eq!((report("de", old, 0), report("tr", old, 0)), (0, 0));
        assert_eq!((report("de", old, 100), report("tr", old, 50)), (100, 150));
        assert_eq!(app.db.get("fresh_numbers"), "{}", "both have reported");
        app.db.delete_user(old).unwrap();
        app.db.set("freed_numbers", "");
        let next = new("next");
        assert_eq!(next, old);
        // de took the old account out and reports; tr was away and comes back with what the old one used there meanwhile
        assert_eq!(report("de", next, 120), 0);
        assert_eq!(report("de", next, 150), 30);
        assert_eq!(report("tr", next, 9_000), 30);
        assert_eq!(report("tr", next, 9_005), 35);
        assert_eq!(app.db.get("fresh_numbers"), "{}");
    }

    /// 4.3: Xray's own counters, never reset: an update of the panel counts nothing twice, a restart of Xray loses nothing
    #[test]
    fn restarts_neither_lose_bytes_nor_count_them_twice() {
        let app = crate::test_app();
        let u = app
            .db
            .create_user("ali", 50.0, 30, 1, "xray", "", "", 0)
            .unwrap();
        let used = || app.db.user(u.id).unwrap().used_bytes;
        let report = |v: Value| crate::xray::panel::ingest(&app, "de1", &v);
        let one = |run: &str, b: i64| json!({ "run": run, "users": { u.id.to_string(): [b] }, "inbounds": { "in-x": b } });
        // (what a server's first report after an account was made has by its number is not its own)
        report(one("p1", 0));
        report(one("p1", 100));
        assert_eq!(used(), 100);
        // the agent restarted: the same process, the same counters
        report(one("p1", 100));
        assert_eq!(used(), 100);
        // Xray restarted; 30 more bytes were counted right before it
        let mut now = one("p2", 5);
        now["before"] = one("p1", 130);
        report(now.clone());
        report(now.clone());
        assert_eq!(used(), 135);
        assert_eq!(crate::xray::panel::ib_traffic(&app)["x"], 135);
        // a process the panel never heard of is not «the one before»: it says nothing new
        now["before"] = one("p0", 9_000);
        now["users"][u.id.to_string()] = json!([6]);
        report(now);
        assert_eq!(used(), 136);
        // how much was counted cannot be read any more: nothing counts twice, and it goes on from here
        app.db.set("xray_prev_de1", "{\"cut");
        app.db.set("xray_ibprev_de1", "{\"cut");
        let inbound = crate::xray::panel::ib_traffic(&app)["x"];
        report(one("p2", 5_000));
        assert_eq!(
            (used(), crate::xray::panel::ib_traffic(&app)["x"]),
            (136, inbound)
        );
        report(one("p2", 5_010));
        assert_eq!(
            (used(), crate::xray::panel::ib_traffic(&app)["x"]),
            (146, inbound + 10)
        );
    }

    /// `last_seen`: written with the traffic, else for who really uses the server, once a minute; a ping's open
    /// connection writes nothing (every write also makes the panel compute its lists afresh)
    #[test]
    fn who_is_online_is_not_written_one_by_one() {
        let app = crate::test_app();
        let new = |n: &str| {
            let u = app.db.create_user(n, 50.0, 30, 1, "xray", "", "", 0);
            u.unwrap().id
        };
        let (moving, idle, ping) = (new("moving"), new("idle"), new("ping"));
        let report = |b: [i64; 3]| {
            let users = json!({ moving.to_string(): [b[0]], idle.to_string(): [b[1]], ping.to_string(): [b[2]] });
            let st = json!({ "run": "p1", "users": users, "online": [moving, idle, ping, 9_999] });
            crate::xray::panel::ingest(&app, "seen-1", &st);
        };
        let seen = || [moving, idle, ping].map(|id| app.db.user(id).unwrap().last_seen > 0);
        let forget = || app.db.exec("UPDATE users SET last_seen=0", &[]).unwrap();
        report([0, 0, 0]);
        assert_eq!(seen(), [false; 3]);
        report([50_000, 50_000, 900]);
        assert_eq!(seen(), [true; 3], "their traffic is counted");
        forget();
        // two are still connected, and only one of them did more than a ping
        report([60_000, 50_000, 900]);
        assert_eq!(seen(), [true, true, false]);
        // not again within the minute: nothing at all is written
        let changes = || app.db.with(|c| c.total_changes());
        let n = changes();
        report([60_000, 50_000, 900]);
        assert_eq!(changes(), n);
        crate::xray::panel::forget_reports("seen-1");
    }
}
