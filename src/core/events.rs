//! What went wrong and what was done, in one place (4.0): the panel's own log for the admin.
//!
//! Two kinds of rows in the `events` table. A PROBLEM is open while it lasts (a server that does not answer, a core
//! that is switched on and does not run, a tunnel that is down, a certificate that cannot be renewed) and closed by
//! itself when it is over; the dashboard says «all is well» only when none is open. A NOTE is something that happened
//! once (an update, a server restarted, a core installed).
//!
//! A server that stops answering shortly after something was done to it from the panel says so: `after` holds what was
//! done and how long before («update», 40 seconds), so the cause is not guessed later from the time.
//!
//! The table stays small: the same row again only counts up, a problem is looked for every 20 seconds from what the
//! panel already holds in memory (nothing is asked for it), and at most `KEEP` rows of `KEEP_DAYS` days are kept.
use crate::guard;
use crate::util::now;
use crate::App;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

pub const INFO: i64 = 1;
pub const WARN: i64 = 2;
pub const ERROR: i64 = 3;

/// Rows kept at most, and for how long a row that is over is kept
const KEEP: i64 = 2000;
const KEEP_DAYS: i64 = 30;
/// The same note again within this long counts up instead of making a new row
const SAME: i64 = 3600;
/// Something done to a server is named as the likely cause of its trouble for this long
const BLAME: i64 = 600;
/// How often the watcher looks, and how many bad looks in a row make a problem (a short hiccup is none)
const EVERY: std::time::Duration = std::time::Duration::from_secs(20);
const BAD_LOOKS: u32 = 3;
/// A server heard from within this long is there
const HEARD: i64 = 60;
/// The certificate is said to be running out this many days before its end (it is renewed 30 days before)
const CERT_DAYS: i64 = 14;
/// A disk or memory filled over this share is a problem
const DISK_FULL: f64 = 0.92;
const MEM_FULL: f64 = 0.95;

#[derive(Default)]
struct Mem {
    /// problem key -> bad looks in a row
    bad: HashMap<String, u32>,
    /// server id -> (what was done to it from the panel, when)
    acts: HashMap<String, (String, i64)>,
    /// node id -> why its last sync failed
    node_err: HashMap<String, String>,
}

fn mem() -> MutexGuard<'static, Mem> {
    static M: OnceLock<Mutex<Mem>> = OnceLock::new();
    M.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Something that happened once. `sid` is the server it is about ("" = the panel as a whole)
pub fn note(app: &App, level: i64, sid: &str, kind: &str, args: Value) {
    let (t, key) = (now(), format!("{}|{}|{}", kind, sid, args));
    let r = app.db.immediate(|c| {
        let again = c
            .execute(
                "UPDATE events SET n=n+1, last=?1 WHERE id=(SELECT id FROM events WHERE key=?2 AND open=0 AND last>?3 ORDER BY id DESC LIMIT 1)",
                rusqlite::params![t, key, t - SAME],
            )
            .map_err(|e| e.to_string())?;
        if again == 0 {
            c.execute(
                "INSERT INTO events(ts,last,level,sid,kind,key,args) VALUES(?1,?1,?2,?3,?4,?5,?6)",
                rusqlite::params![t, level, sid, kind, key, args.to_string()],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    });
    if let Err(e) = r {
        eprintln!("events: {} not kept: {}", kind, e);
    }
}

/// Something was done to server `sid` from the panel (`what`: update, reboot, cores, ports, domain, os_update,
/// tunnel, replace): noted, and named as the cause if the server stops answering now
pub fn acted(app: &App, sid: &str, what: &str) {
    acted_about(app, sid, what, json!({}));
}

/// `acted`, and what exactly was done: the fields of `about` are kept with the note, for the list to say
pub fn acted_about(app: &App, sid: &str, what: &str, mut about: Value) {
    mem()
        .acts
        .insert(sid.to_string(), (what.to_string(), now()));
    about["what"] = json!(what);
    note(app, INFO, sid, "action", about);
}

/// The admin did something that can be the cause of nothing: the list says it, no more
pub fn did(app: &App, sid: &str, what: &str) {
    note(app, INFO, sid, "action", json!({ "what": what }));
}

/// Why the panel could not sync with node `nid` just now (None = it answered)
pub fn node_answer(nid: &str, error: Option<&str>) {
    let mut m = mem();
    match error {
        Some(e) => {
            m.node_err
                .insert(nid.to_string(), e.chars().take(300).collect());
        }
        None => {
            m.node_err.remove(nid);
        }
    }
}

/// {what, secs}: the last thing done to `sid` before `t`, when it was recent enough to be the cause
fn blame(acts: &HashMap<String, (String, i64)>, sid: &str, t: i64) -> Value {
    match acts.get(sid) {
        Some((what, at)) if t >= *at && t - at <= BLAME => {
            json!({ "what": what, "secs": t - at })
        }
        _ => Value::Null,
    }
}

/// One thing the watcher looks at
struct Look {
    key: String,
    sid: String,
    level: i64,
    kind: &'static str,
    ok: bool,
    args: Value,
}

impl Look {
    fn new(kind: &'static str, id: &str, sid: &str, level: i64, ok: bool, args: Value) -> Look {
        Look {
            key: format!("{}:{}", kind, id),
            sid: sid.to_string(),
            level,
            kind,
            ok,
            args,
        }
    }
}

/// Everything there is to look at, from what the panel holds in memory now
fn looks(app: &App, t: i64) -> Vec<Look> {
    let mut v = vec![];
    let nodes = app.db.nodes();
    let servers = crate::agents::servers(app);
    let node_err = mem().node_err.clone();
    let mut up: HashSet<String> = HashSet::from(["local".to_string()]);
    for s in &servers {
        let node = nodes.iter().find(|n| n.id == s.node);
        let heard = crate::agents::agent_state(&s.id)
            .map(|x| x.0)
            .unwrap_or(0)
            .max(node.map(|n| n.last_sync).unwrap_or(0));
        // never heard from: it is being installed, not lost
        if heard == 0 && s.node.is_empty() {
            continue;
        }
        let ok = t - heard < HEARD || node.is_some_and(|n| n.enabled && n.online);
        if ok {
            up.insert(s.id.clone());
        }
        let why = node_err.get(&s.node).cloned().unwrap_or_default();
        v.push(Look::new(
            "server_offline",
            &s.id,
            &s.id,
            ERROR,
            ok,
            json!({ "last": heard, "error": why }),
        ));
        // the machine answers and its VPN part does not
        if let Some(n) = node.filter(|n| n.enabled && ok) {
            v.push(Look::new(
                "vpn_unreachable",
                &s.id,
                &s.id,
                ERROR,
                n.online,
                json!({ "error": why }),
            ));
        }
        look_machine(&mut v, &s.id, &crate::agents::agent_stats(&s.id));
    }
    for n in &nodes {
        let sid = servers
            .iter()
            .find(|s| s.node == n.id)
            .map(|s| s.id.clone())
            .unwrap_or_else(|| {
                if n.id == "local" {
                    n.id.clone()
                } else {
                    format!("node:{}", n.id)
                }
            });
        let own = sid.starts_with("node:");
        if own && n.enabled {
            let why = node_err.get(&n.id).cloned().unwrap_or_default();
            v.push(Look::new(
                "server_offline",
                &sid,
                &sid,
                ERROR,
                n.online,
                json!({ "last": n.last_sync, "error": why }),
            ));
            if n.online {
                up.insert(sid.clone());
            }
        }
        let info = crate::api::node_info(n);
        if own || n.id == "local" {
            look_machine(&mut v, &sid, &info["stats"]);
        }
        if n.enabled && (n.online || n.id == "local") {
            look_cores(app, &mut v, &sid, &n.id, &info);
        }
    }
    look_xray(app, &mut v, &up);
    look_tunnels(&mut v, &up, t);
    look_panel(app, &mut v, t);
    v
}

/// The disk and the memory of a machine
fn look_machine(v: &mut Vec<Look>, sid: &str, stats: &Value) {
    for (kind, used, total, limit) in [
        ("disk_full", "disk_used", "disk_total", DISK_FULL),
        ("mem_full", "mem_used", "mem_total", MEM_FULL),
    ] {
        let (u, all) = (
            stats[used].as_f64().unwrap_or(0.0),
            stats[total].as_f64().unwrap_or(0.0),
        );
        if all > 0.0 {
            v.push(Look::new(
                kind,
                sid,
                sid,
                WARN,
                u / all < limit,
                json!({ "pct": (u / all * 100.0).round() }),
            ));
        }
    }
}

/// The VPN cores switched on at a node: installed and running, or why not
fn look_cores(app: &App, v: &mut Vec<Look>, sid: &str, nid: &str, info: &Value) {
    let here = info["installed"].as_array();
    for (core, unit, _) in crate::cores::CORES {
        let id = format!("{}:{}", sid, core);
        let on = !crate::cores::is_off(app, nid, core);
        let installed = here.is_none_or(|l| l.iter().any(|x| x == core));
        let setup = &info["core_setup"][core];
        let failed = setup["state"] == "failed";
        let tail = setup["tail"].as_str().unwrap_or("").lines().last();
        v.push(Look::new(
            "core_install_failed",
            &id,
            sid,
            ERROR,
            !(on && !installed && failed),
            json!({ "core": core, "error": tail.unwrap_or("") }),
        ));
        let state = info["services"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|s| s["unit"] == unit);
        v.push(Look::new(
            "core_down",
            &id,
            sid,
            ERROR,
            !(on && installed) || state.is_some_and(|s| s["active"] == true),
            json!({ "core": core, "state": state.map(|s| s["state"].clone()).unwrap_or(json!("stopped")) }),
        ));
    }
}

/// Xray on the servers that should run it, and the certificates of its inbounds
fn look_xray(app: &App, v: &mut Vec<Look>, up: &HashSet<String>) {
    for (sid, st) in crate::xray::panel::watched(app) {
        if !up.contains(&sid) {
            continue;
        }
        let error = ["deploy_error", "error"]
            .iter()
            .find_map(|k| st[*k].as_str().filter(|e| !e.is_empty()))
            .unwrap_or("");
        v.push(Look::new(
            "xray_down",
            &sid,
            &sid,
            ERROR,
            st["active"] == true && error.is_empty(),
            json!({ "error": error }),
        ));
        for (domain, e) in st["cert_errors"].as_object().into_iter().flatten() {
            v.push(Look::new(
                "cert_failed",
                domain,
                &sid,
                ERROR,
                false,
                json!({ "domain": domain, "error": e }),
            ));
        }
    }
    for (id, name, sid, target) in crate::xray::panel::relayed_targets(app) {
        v.push(Look::new(
            "open_relay",
            &id,
            &sid,
            ERROR,
            false,
            json!({ "inbound": name, "target": target }),
        ));
    }
}

/// The tunnel controller, its agents on the servers that are up, and every tunnel between two of those
fn look_tunnels(v: &mut Vec<Look>, up: &HashSet<String>, t: i64) {
    let s = crate::tunnelapi::snapshot();
    if s.at == 0 && s.error.is_empty() {
        return;
    }
    v.push(Look::new(
        "tunnel_controller",
        "",
        "local",
        ERROR,
        s.error.is_empty(),
        json!({ "error": s.error }),
    ));
    if !s.error.is_empty() {
        return;
    }
    let mut agents: HashSet<String> = HashSet::new();
    for a in s.agents.iter().filter(|a| a.enrolled) {
        let sid = crate::tunnelapi::server_id(&a.id);
        if a.online(t) {
            agents.insert(sid.clone());
        }
        if up.contains(&sid) {
            v.push(Look::new(
                "tunnel_agent",
                &sid,
                &sid,
                ERROR,
                a.online(t),
                json!({}),
            ));
        }
    }
    for x in s.tunnels.iter().filter(|x| x.enabled) {
        if !agents.contains(&x.entry) || !agents.contains(&x.exit) {
            continue;
        }
        let Some(r) = s.routes.iter().find(|r| r.id == x.id) else {
            continue;
        };
        let error = [&r.exit_status, &r.entry_status]
            .iter()
            .find_map(|e| e["error"].as_str().filter(|e| !e.is_empty()))
            .unwrap_or("")
            .to_string();
        v.push(Look::new(
            "tunnel_down",
            &x.id,
            &x.entry,
            ERROR,
            r.up,
            json!({ "name": x.name, "error": error }),
        ));
        if let (true, Some(w)) = (r.up, r.judged.window) {
            let slow = w.ping >= crate::tunnelapi::TUNNEL_SLOW_MS;
            v.push(Look::new(
                "tunnel_bad",
                &x.id,
                &x.entry,
                WARN,
                !slow && r.judged.bad != Some(true),
                json!({ "name": x.name, "ping": w.ping, "loss": w.loss, "jitter": w.jit }),
            ));
        }
    }
}

/// `certbot::health`, read again every ten minutes only (it asks openssl)
fn cert_health(domain: &str, t: i64) -> Value {
    type Seen = HashMap<String, (i64, Value)>;
    static SEEN: OnceLock<Mutex<Seen>> = OnceLock::new();
    let mut s = SEEN
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    s.retain(|_, (at, _)| t - *at < 600);
    s.entry(domain.to_string())
        .or_insert_with(|| (t, crate::certbot::health(domain)))
        .1
        .clone()
}

/// The panel itself: its certificates, the backup, the sales bot
fn look_panel(app: &App, v: &mut Vec<Look>, t: i64) {
    for (domain, sid) in crate::certbot::watched(app) {
        let h = cert_health(&domain, t);
        let (days, error) = (h["cert_days"].as_i64(), h["renew_error"].as_str());
        let error = error.unwrap_or("");
        v.push(Look::new(
            "cert_failed",
            &domain,
            &sid,
            ERROR,
            days.is_none_or(|d| d > CERT_DAYS) && error.is_empty(),
            json!({ "domain": domain, "days": days, "error": error }),
        ));
    }
    let status = app.db.get("tgb_status");
    v.push(Look::new(
        "backup_failed",
        "",
        "",
        ERROR,
        !app.db.on("backup_on") || !status.starts_with("error"),
        json!({ "error": status.trim_start_matches("error: ") }),
    ));
    v.push(Look::new(
        "no_report_bot",
        "",
        "",
        WARN,
        !app.db.on("backup_on") || !crate::monitor::mon_token(app).is_empty(),
        json!({}),
    ));
    if !crate::bot::bot_token(app).is_empty() && !app.db.on("bot_paused") {
        let alive = app.bot_alive.load(std::sync::atomic::Ordering::Relaxed);
        let clash: i64 = app.db.get("bot_conflict").parse().unwrap_or(0);
        v.push(Look::new(
            "bot_offline",
            "",
            "",
            ERROR,
            t - alive < 300,
            json!({ "error": app.db.get("bot_poll_error") }),
        ));
        v.push(Look::new(
            "bot_shared",
            "",
            "",
            ERROR,
            t - clash > 600,
            json!({}),
        ));
    }
}

/// One round: opens the problems that lasted `BAD_LOOKS` looks, keeps the open ones current, closes the ones that are
/// over or that nobody looks at any more (the server, the tunnel or the inbound is gone)
fn round(app: &App, looks: Vec<Look>, t: i64) -> Result<(), String> {
    let open: HashMap<String, (i64, i64, String)> = app
        .db
        .rows(
            "SELECT key,id,last,args FROM events WHERE open=1",
            [],
            |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))),
        )?
        .into_iter()
        .collect();
    let mut m = mem();
    let keys: HashSet<&str> = looks.iter().map(|l| l.key.as_str()).collect();
    m.bad.retain(|k, _| keys.contains(k.as_str()));
    let close = |id: &i64| {
        app.db
            .exec("UPDATE events SET open=0, closed=?1 WHERE id=?2", &[&t, id])
    };
    for l in &looks {
        if l.ok {
            m.bad.remove(&l.key);
            if let Some((id, ..)) = open.get(&l.key) {
                close(id)?;
            }
            continue;
        }
        let n = m.bad.entry(l.key.clone()).or_default();
        *n = n.saturating_add(1);
        match open.get(&l.key) {
            Some((id, last, args)) => {
                // its numbers are kept current, at most once a minute; what it began with stays
                if t - last >= 60 {
                    let mut a = l.args.clone();
                    if let Ok(was) = serde_json::from_str::<Value>(args) {
                        if was["after"].is_object() {
                            a["after"] = was["after"].clone();
                        }
                    }
                    app.db.exec(
                        "UPDATE events SET last=?1, args=?2 WHERE id=?3",
                        &[&t, &a.to_string(), id],
                    )?;
                }
            }
            None if *n >= BAD_LOOKS => {
                let mut a = l.args.clone();
                let after = blame(&m.acts, &l.sid, t - i64::from(BAD_LOOKS - 1) * 20);
                if after.is_object() {
                    a["after"] = after;
                }
                app.db.exec(
                    "INSERT INTO events(ts,last,level,sid,kind,key,args,open) VALUES(?1,?1,?2,?3,?4,?5,?6,1)",
                    &[&t, &l.level, &l.sid, &l.kind, &l.key, &a.to_string()],
                )?;
            }
            None => {}
        }
    }
    for (_, (id, ..)) in open.iter().filter(|(k, _)| !keys.contains(k.as_str())) {
        close(id)?;
    }
    m.acts.retain(|_, (_, at)| t - *at <= BLAME);
    Ok(())
}

/// Old rows go: over `KEEP`, or over and older than `KEEP_DAYS`; an open problem never does
fn trim(app: &App, t: i64) -> Result<(), String> {
    app.db.exec(
        "DELETE FROM events WHERE open=0 AND (last<?1 OR id<=(SELECT id FROM events ORDER BY id DESC LIMIT 1 OFFSET ?2))",
        &[&(t - KEEP_DAYS * 86400), &KEEP],
    )?;
    Ok(())
}

/// A server left the panel: nothing about it stays here
pub fn forget_server(app: &App, sid: &str) {
    {
        let mut m = mem();
        m.acts.remove(sid);
        m.node_err.remove(sid);
    }
    if let Err(e) = app.db.exec("DELETE FROM events WHERE sid=?1", &[&sid]) {
        eprintln!("events: those of server {} stay: {}", sid, e);
    }
}

pub async fn watch(app: Arc<App>) {
    // after a start the servers need a moment to report again
    tokio::time::sleep(std::time::Duration::from_secs(90)).await;
    let mut n = 0u32;
    loop {
        // while the panel is being moved its servers look away
        if !crate::migrate::frozen() {
            let a = app.clone();
            let first = n.is_multiple_of(180);
            // the certificates are read from the disk
            let r = tokio::task::spawn_blocking(move || {
                let t = now();
                round(&a, looks(&a, t), t)?;
                if first {
                    trim(&a, t)?;
                }
                Ok::<(), String>(())
            })
            .await;
            match r {
                Ok(Ok(())) => {}
                Ok(Err(e)) => eprintln!("events: a round was not kept: {}", e),
                Err(e) => eprintln!("events: a round stopped: {}", e),
            }
            n = n.wrapping_add(1);
        }
        tokio::time::sleep(EVERY).await;
    }
}

pub fn router() -> Router<Arc<App>> {
    Router::new().route("/api/events", get(list).delete(clear))
}

/// GET /api/events?limit=&before=<id>&level=&sid=&open=1 → { events: [newest first], open: how many problems last }
async fn list(
    State(app): State<Arc<App>>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    guard!(app, h, "admin");
    let num = |k: &str, d: i64| q.get(k).and_then(|x| x.parse::<i64>().ok()).unwrap_or(d);
    let limit = num("limit", 100).clamp(1, 500);
    let sid = q.get("sid").cloned().unwrap_or_default();
    let names = crate::agents::server_names(&app);
    let rows = app.db.rows(
        "SELECT id,ts,last,n,level,sid,kind,args,open,closed FROM events
         WHERE id<?1 AND level>=?2 AND (?3='' OR sid=?3) AND (?4=0 OR open=1)
         ORDER BY open DESC, last DESC, id DESC LIMIT ?5",
        rusqlite::params![
            num("before", i64::MAX),
            num("level", INFO),
            sid,
            num("open", 0),
            limit
        ],
        |r| {
            let sid: String = r.get(5)?;
            let args: String = r.get(7)?;
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "ts": r.get::<_, i64>(1)?, "last": r.get::<_, i64>(2)?, "n": r.get::<_, i64>(3)?,
                "level": r.get::<_, i64>(4)?, "server": names.get(sid.trim_start_matches("node:")).or_else(|| names.get(&sid)), "sid": sid,
                "kind": r.get::<_, String>(6)?, "args": serde_json::from_str::<Value>(&args).unwrap_or(Value::Null),
                "open": r.get::<_, i64>(8)? == 1, "closed": r.get::<_, i64>(9)?,
            }))
        },
    );
    match rows {
        Ok(v) => Json(json!({
            "events": v,
            "open": app.db.count("SELECT COUNT(*) FROM events WHERE open=1 AND level>=2"),
        }))
        .into_response(),
        Err(e) => {
            eprintln!("events: {}", e);
            crate::api::err(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "the events could not be read",
            )
        }
    }
}

/// DELETE /api/events: the rows that are over go; the problems that last stay
async fn clear(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    guard!(app, h, "admin");
    match app.db.exec("DELETE FROM events WHERE open=0", &[]) {
        Ok(n) => Json(json!({ "ok": true, "removed": n })).into_response(),
        Err(e) => {
            eprintln!("events: {}", e);
            crate::api::err(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "the events could not be removed",
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(app: &App) -> Vec<(String, i64, i64, String)> {
        app.db
            .rows("SELECT kind,open,n,args FROM events ORDER BY id", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .unwrap()
    }

    fn down(sid: &str, ok: bool) -> Vec<Look> {
        vec![Look::new(
            "server_offline",
            sid,
            sid,
            ERROR,
            ok,
            json!({ "last": 5 }),
        )]
    }

    /// A problem opens after some bad looks, names what was done to the server just before, and closes by itself
    #[test]
    fn a_problem_opens_with_its_cause_and_closes_when_it_is_over() {
        let app = crate::test_app();
        let sid = crate::util::rand_token(8);
        acted(&app, &sid, "update");
        let t = now() + 60;
        for i in 0..2 {
            round(&app, down(&sid, false), t + i * 20).unwrap();
        }
        assert!(rows(&app).iter().all(|r| r.0 != "server_offline"));
        round(&app, down(&sid, false), t + 40).unwrap();
        let r = rows(&app);
        let e = r.iter().find(|r| r.0 == "server_offline").unwrap();
        assert_eq!(e.1, 1);
        let a: Value = serde_json::from_str(&e.3).unwrap();
        assert_eq!(a["after"]["what"], "update");
        assert!(a["after"]["secs"].as_i64().unwrap() <= 61);
        // it lasts: still one row, and its cause stays
        round(&app, down(&sid, false), t + 200).unwrap();
        assert_eq!(rows(&app).len(), r.len());
        assert!(rows(&app).last().unwrap().3.contains("update"));
        round(&app, down(&sid, true), t + 220).unwrap();
        assert_eq!(rows(&app).last().unwrap().1, 0);
        // a hiccup of one look is no problem
        round(&app, down(&sid, false), t + 240).unwrap();
        round(&app, down(&sid, true), t + 260).unwrap();
        assert_eq!(rows(&app).len(), r.len());
    }

    /// The server was deleted: its open problem closes even though nobody looks at it any more, then nothing is left
    #[test]
    fn a_gone_server_leaves_no_event() {
        let app = crate::test_app();
        let sid = crate::util::rand_token(8);
        let t = now();
        for i in 0..3 {
            round(&app, down(&sid, false), t + i * 20).unwrap();
        }
        assert_eq!(rows(&app).last().unwrap().1, 1);
        round(&app, vec![], t + 60).unwrap();
        assert_eq!(rows(&app).last().unwrap().1, 0);
        note(&app, INFO, &sid, "action", json!({ "what": "reboot" }));
        forget_server(&app, &sid);
        assert!(rows(&app).is_empty());
    }

    #[test]
    fn the_same_note_counts_up_and_the_table_stays_small() {
        let app = crate::test_app();
        for _ in 0..5 {
            note(&app, INFO, "s", "action", json!({ "what": "cores" }));
        }
        note(&app, INFO, "s", "action", json!({ "what": "ports" }));
        let r = rows(&app);
        assert_eq!((r.len(), r[0].2, r[1].2), (2, 5, 1));
        app.db
            .immediate(|c| {
                for i in 0..KEEP + 50 {
                    c.execute(
                        "INSERT INTO events(ts,last,level,kind,key) VALUES(?1,?1,1,'x',?2)",
                        rusqlite::params![now(), i.to_string()],
                    )
                    .map_err(|e| e.to_string())?;
                }
                // an old one that is over, and an old problem that still lasts
                c.execute("INSERT INTO events(ts,last,level,kind,key,open) VALUES(1,1,3,'old','o1',0),(1,1,3,'lasts','o2',1)", [])
                    .map_err(|e| e.to_string())?;
                Ok(())
            })
            .unwrap();
        trim(&app, now()).unwrap();
        assert!(app.db.count("SELECT COUNT(*) FROM events") <= KEEP + 1);
        assert_eq!(
            app.db.count("SELECT COUNT(*) FROM events WHERE kind='old'"),
            0
        );
        assert_eq!(
            app.db
                .count("SELECT COUNT(*) FROM events WHERE kind='lasts'"),
            1
        );
    }

    /// Only an admin reads or clears the events; clearing keeps what is still wrong
    #[tokio::test]
    async fn the_events_are_the_admins_and_clearing_keeps_open_problems() {
        use tower::ServiceExt;
        let app = crate::test_app();
        let t = now();
        for i in 0..3 {
            round(&app, down("s1", false), t + i * 20).unwrap();
        }
        note(&app, INFO, "s1", "action", json!({ "what": "cores" }));
        let call = |method: &str, auth: String| {
            let r = axum::http::Request::builder()
                .method(method)
                .uri("/api/events?limit=10")
                .header("authorization", auth)
                .header("x-forwarded-for", "203.0.113.99")
                .body(axum::body::Body::empty())
                .unwrap();
            let app = app.clone();
            async move {
                let res = crate::api::master_router(app).oneshot(r).await.unwrap();
                let st = res.status().as_u16();
                let b = axum::body::to_bytes(res.into_body(), 1 << 20)
                    .await
                    .unwrap();
                (st, serde_json::from_slice::<Value>(&b).unwrap_or(json!({})))
            }
        };
        assert_eq!(call("GET", "Bearer nope".into()).await.0, 401);
        assert_eq!(call("DELETE", "Bearer nope".into()).await.0, 401);
        let me = format!("Bearer {}", crate::auth::test_session(&app));
        let (st, v) = call("GET", me.clone()).await;
        assert_eq!((st, v["open"].as_i64()), (200, Some(1)), "{}", v);
        // what is still wrong comes first
        assert_eq!(v["events"][0]["kind"], "server_offline");
        assert_eq!(call("DELETE", me.clone()).await.0, 200);
        let (_, v) = call("GET", me).await;
        assert_eq!(v["events"].as_array().unwrap().len(), 1);
    }
}
