//! Keeping the panel clean of servers that are gone: a sweep of what removed servers left behind (at
//! start and once a day), and the removal of a server that stays offline for too long (Settings).
use crate::App;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Every key that is a live server: VPN node ids, agent server ids and "local"
fn live_ids(app: &App) -> (HashSet<String>, HashSet<String>) {
    let nodes: HashSet<String> = app.db.nodes().into_iter().map(|n| n.id).collect();
    let mut agents: HashSet<String> = crate::agents::servers(app)
        .into_iter()
        .map(|s| s.id)
        .collect();
    agents.insert("local".into());
    (nodes, agents)
}

/// Removes every setting that names a server that no longer exists (left by deletes of older versions
/// or by a delete that did not reach every part) and says what it removed. Cheap; run at start and daily.
pub fn sweep(app: &App) -> Vec<String> {
    let (nodes, agents) = live_ids(app);
    let mut gone: Vec<String> = vec![];
    // apps of users that stopped using them (a bound device stays, see devices.rs)
    crate::devices::prune(app);
    // hidden plan rows (upgrade invoices, custom purchases) nothing bought: an old quote is never paid
    match crate::upgrade::prune(&app.db, crate::util::now()) {
        Ok(0) => {}
        Ok(n) => gone.push(format!("{} unused invoice plans", n)),
        Err(e) => eprintln!("cleanup: unused invoice plans: {}", e),
    }
    // per node settings
    for id in crate::cores::load(app)
        .into_keys()
        .filter(|id| !nodes.contains(id))
    {
        crate::cores::forget(app, &id);
        gone.push(format!("core switches {}", id));
    }
    // the second config of servers ("node:<id>", an agent server id or "local")
    for key in crate::twin::all(app).into_keys() {
        let live = match key.strip_prefix("node:") {
            Some(nid) => nodes.contains(nid),
            None => agents.contains(&key),
        };
        if !live {
            crate::twin::forget(app, &key);
            gone.push(format!("tunnel domain {}", key));
        }
    }
    // the exit country of servers ("<node id>", "srv:<id>", "xray:<id>")
    let geo: Vec<String> = serde_json::from_str::<HashMap<String, Value>>(&app.db.get("exit_geo"))
        .map(|m| m.into_keys().collect())
        .unwrap_or_default();
    let dead_geo: Vec<String> = geo
        .into_iter()
        .filter(|k| match k.split_once(':') {
            Some(("srv", id)) | Some(("xray", id)) => !agents.contains(id),
            Some(_) => false,
            None => !nodes.contains(k) && k != "local",
        })
        .collect();
    if !dead_geo.is_empty() {
        crate::exitgeo::forget(app, &dead_geo);
        gone.extend(dead_geo.iter().map(|k| format!("exit country {}", k)));
    }
    // users' server lists (a user who had only gone servers moves to the panel server: an empty list
    // would mean every server)
    for u in app.db.users() {
        let list: Vec<&str> = u
            .nodes
            .split(',')
            .map(|x| x.trim())
            .filter(|x| !x.is_empty())
            .collect();
        let keep: Vec<&str> = list
            .iter()
            .copied()
            .filter(|x| *x == "local" || nodes.contains(*x))
            .collect();
        if keep.len() != list.len() {
            let v = if keep.is_empty() {
                "local".to_string()
            } else {
                keep.join(",")
            };
            match app
                .db
                .exec("UPDATE users SET nodes=?1 WHERE id=?2", &[&v, &u.id])
            {
                Ok(_) => gone.push(format!(
                    "{}: {} gone server(s)",
                    u.username,
                    list.len() - keep.len()
                )),
                Err(e) => eprintln!("cleanup: the servers of {} not updated: {}", u.username, e),
            }
        }
    }
    // the agent cores switched off on servers that are gone
    for sid in crate::access::agent_off_ids(app)
        .into_iter()
        .filter(|id| !agents.contains(id))
    {
        crate::access::forget_agent(app, &sid);
        gone.push(format!("agent switches {}", sid));
    }
    // the offline clocks of servers that are gone ("node:<id>" or an agent server id)
    let dead: Vec<String> = edit_since(app, |m| {
        let dead: Vec<String> = m
            .keys()
            .filter(|k| match k.strip_prefix("node:") {
                Some(nid) => !nodes.contains(nid),
                None => !agents.contains(*k),
            })
            .cloned()
            .collect();
        for k in &dead {
            m.remove(k);
        }
        dead
    });
    gone.extend(dead.into_iter().map(|k| format!("offline clock {}", k)));
    for g in &gone {
        eprintln!("cleanup: removed {}", g);
    }
    gone
}

pub async fn sweep_loop(app: Arc<App>) {
    loop {
        if !crate::migrate::frozen() {
            sweep(&app);
        }
        tokio::time::sleep(std::time::Duration::from_secs(86400)).await;
    }
}

// ------------------------------------------------------------------ servers offline for too long

/// Settings: on (default), hours (default 24), Iran servers too (default off: when Iran's internet is
/// cut its servers can be away for days, and removing them would take every tunnel with them)
pub fn auto_settings(app: &App) -> (bool, i64, bool) {
    let hours = app
        .db
        .get("autodel_hours")
        .parse::<i64>()
        .unwrap_or(24)
        .clamp(1, 24 * 30);
    // 3.68: off unless the admin switched it on («1»); a server that stays offline is only reported (the warning
    // at half the time still comes through the report bot)
    (
        app.db.get("autodel_on") == "1",
        hours,
        app.db.get("autodel_iran") == "1",
    )
}

/// Every server the panel could remove: (key, name, Iran, online now)
fn candidates(app: &App) -> Vec<(String, String, bool, bool)> {
    let now = crate::util::now();
    let nodes = app.db.nodes();
    let mut out = vec![];
    let list = crate::agents::servers(app);
    // where each server is: the location set, else the one guessed from what it does and its IP's country
    // (an Iran relay with no location set must not count as abroad: an Iran internet cut would remove it)
    let locs = crate::agents::server_locs(app);
    for s in &list {
        let agent_on = crate::agents::agent_state(&s.id)
            .map(|(at, ..)| now - at < 300)
            .unwrap_or(false);
        let node_on = !s.node.is_empty() && nodes.iter().any(|n| n.id == s.node && n.online);
        let ir = is_iran(app, s, locs.get(&s.id).map(|x| x.0.as_str()).unwrap_or(""));
        out.push((s.id.clone(), s.name.clone(), ir, agent_on || node_on));
    }
    // VPN nodes with no agent server next to them
    for n in nodes
        .iter()
        .filter(|n| n.id != "local" && !list.iter().any(|s| s.node == n.id))
    {
        out.push((
            format!("node:{}", n.id),
            n.name.clone(),
            crate::exitgeo::cc(app, &n.id) == "IR",
            n.online,
        ));
    }
    out
}

/// An Iran server, by any sign: its location (set or guessed), the country of its agent's or its node's IP
fn is_iran(app: &App, s: &crate::agents::TServer, loc: &str) -> bool {
    s.loc == "iran"
        || loc == "iran"
        || crate::exitgeo::cc(app, &crate::exitgeo::srv_key(&s.id)) == "IR"
        || (!s.node.is_empty() && crate::exitgeo::cc(app, &s.node) == "IR")
}

/// A span for the admin in Persian: whole hours (rounded), or minutes when under an hour
fn span_fa(secs: i64) -> String {
    let secs = secs.max(0);
    if secs < 3600 {
        format!("{} دقیقه", ((secs + 30) / 60).max(1))
    } else {
        format!("{} ساعت", (secs + 1800) / 3600)
    }
}

/// The warning sent at half the time: how long the server has been away and how long until removal
fn warn_text(panel: &str, name: &str, away: i64, left: i64) -> String {
    format!(
        "⚠️ {} · سرور «{}» {} است که آفلاین است و اگر برنگردد {} دیگر خودکار حذف می‌شود.",
        panel,
        name,
        span_fa(away),
        span_fa(left)
    )
}

pub async fn offline_loop(app: Arc<App>) {
    // after a start the agents need a few minutes to report again
    tokio::time::sleep(std::time::Duration::from_secs(600)).await;
    loop {
        if !crate::migrate::frozen() {
            offline_round(&app).await;
        }
        tokio::time::sleep(std::time::Duration::from_secs(600)).await;
    }
}

type Since = HashMap<String, (i64, bool)>;

/// One read-change-write of the offline clocks at a time (the round and the sweep)
fn edit_since<T>(app: &App, f: impl FnOnce(&mut Since) -> T) -> T {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _g = L.lock().unwrap_or_else(|e| e.into_inner());
    let raw = app.db.get("offline_since");
    let mut m: Since = if raw.trim().is_empty() {
        Since::new()
    } else {
        serde_json::from_str(&raw).unwrap_or_else(|e| {
            eprintln!(
                "auto-remove: the offline clocks were damaged ({}): counted again",
                e
            );
            Since::new()
        })
    };
    let out = f(&mut m);
    app.db.set("offline_since", &json!(m).to_string());
    out
}

/// What one round decides: the warnings to send now and the servers to remove now
#[derive(Debug, Default, PartialEq)]
struct Round {
    warn: Vec<(String, i64)>,
    remove: Vec<(String, String)>,
}

/// One round over the servers. Only a server the auto-remove counts has a clock: while it is off (or the
/// server is in Iran and Iran is left out) no clock runs, so switching it on later never removes a
/// server at once for an absence nobody was counting. A server is warned first and removed only on a
/// later round, never both at once.
fn decide(
    since: &mut Since,
    list: &[(String, String, bool, bool)],
    now: i64,
    on: bool,
    hours: i64,
    iran: bool,
) -> Round {
    let mut r = Round::default();
    // every server away at once is the panel's own network, not the servers: nothing is counted
    if !list.is_empty() && list.iter().all(|c| !c.3) {
        return r;
    }
    let counted = |c: &(String, String, bool, bool)| on && !c.3 && !(c.2 && !iran);
    since.retain(|k, _| list.iter().any(|c| &c.0 == k && counted(c)));
    for c in list.iter().filter(|c| counted(c)) {
        let e = since.entry(c.0.clone()).or_insert((now, false));
        let away = now - e.0;
        if !e.1 {
            if away >= hours * 1800 {
                e.1 = true;
                r.warn.push((c.1.clone(), away));
            }
            continue;
        }
        if away >= hours * 3600 {
            r.remove.push((c.0.clone(), c.1.clone()));
        }
    }
    r
}

async fn offline_round(app: &Arc<App>) {
    let (on, hours, iran) = auto_settings(app);
    let now = crate::util::now();
    let list = candidates(app);
    let round = edit_since(app, |m| decide(m, &list, now, on, hours, iran));
    for (name, away) in &round.warn {
        // the warning says the time left to the removal (at least one more round)
        let left = (hours * 3600 - away).max(600);
        crate::backup::tell_admin(
            app,
            &warn_text(&app.db.get("panel_name"), name, *away, left),
        )
        .await;
    }
    if round.remove.is_empty() {
        return;
    }
    // a backup right before, so a removal can be undone
    if let Err(e) = crate::backup::send_backup(app).await {
        // no Telegram backup: one kept on the panel server instead ({data}/before-autoremove.*)
        let pass = crate::backup::backup_pass(app);
        match tokio::task::block_in_place(|| crate::backup::make_archive(app, &pass)) {
            Ok((bytes, name)) => {
                let ext = if name.ends_with(".kbk") {
                    "kbk"
                } else {
                    "tar.gz"
                };
                let path = format!("{}/before-autoremove.{}", app.data_dir(), ext);
                if let Err(e3) = crate::util::write_private_bytes(&path, &bytes) {
                    eprintln!(
                        "auto-remove: the backup before it was not kept ({}; {}), removing anyway",
                        e, e3
                    );
                }
            }
            Err(e2) => eprintln!(
                "auto-remove: no backup before it ({}; {}), removing anyway",
                e, e2
            ),
        }
    }
    // the backup took a while: a server that came back (or a setting switched off) in the meantime stays
    let (on, hours, iran) = auto_settings(app);
    let fresh = candidates(app);
    for (key, name) in round.remove {
        let still = on && fresh.iter().any(|c| c.0 == key && !c.3 && !(c.2 && !iran));
        if !still || crate::migrate::frozen() {
            eprintln!(
                "auto-remove: {} is back (or auto-remove is off now): kept",
                name
            );
            continue;
        }
        match crate::servers::purge_server(app, &key, true) {
            Ok(_) => {
                eprintln!(
                    "auto-remove: {} was offline for {} hours: removed",
                    name, hours
                );
                crate::backup::tell_admin(
                    app,
                    &format!(
                        "🗑 {} · سرور «{}» بیش از {} ساعت آفلاین بود و از پنل حذف شد.",
                        app.db.get("panel_name"),
                        name,
                        hours
                    ),
                )
                .await;
            }
            Err((_, e)) => eprintln!("auto-remove: {}: {}", name, e),
        }
        edit_since(app, |m| m.remove(&key));
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{atomic::AtomicI64, Arc, Mutex};

    #[test]
    fn the_offline_warning_says_the_right_time() {
        // 24 hours: the warning comes at 12 hours away, 12 left
        assert_eq!(
            super::warn_text("P", "X", 12 * 3600, 12 * 3600),
            "⚠️ P · سرور «X» 12 ساعت است که آفلاین است و اگر برنگردد 12 ساعت دیگر خودکار حذف می‌شود."
        );
        // 1 hour: at 30 minutes (and 10 minutes late by the loop) it is minutes, not "0 hours"
        assert_eq!(super::span_fa(1800), "30 دقیقه");
        assert_eq!(super::span_fa(1200), "20 دقیقه");
        assert_eq!(super::span_fa(0), "1 دقیقه");
        assert_eq!(super::span_fa(3 * 3600 - 600), "3 ساعت");
    }

    fn test_app() -> (Arc<crate::App>, std::path::PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("kanki-cleanup-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open(dir.join("kanki.db").to_str().unwrap());
        let app = Arc::new(crate::App {
            db,
            env: HashMap::new(),
            hy2_allowed: Mutex::new(HashMap::new()),
            limits: Mutex::new(HashMap::new()),
            reported: Mutex::new(HashMap::new()),
            login_fails: Mutex::new(HashMap::new()),
            sync_lock: tokio::sync::Mutex::new(()),
            bot_alive: AtomicI64::new(0),
            http: reqwest::Client::new(),
            http_insecure: reqwest::Client::new(),
            pin_clients: Mutex::new(HashMap::new()),
        });
        (app, dir)
    }

    fn c(id: &str, ir: bool, online: bool) -> (String, String, bool, bool) {
        (id.to_string(), id.to_uppercase(), ir, online)
    }

    #[test]
    fn an_offline_server_is_warned_then_removed_and_only_while_counted() {
        let h = 24;
        let list = vec![
            c("a", false, false),
            c("b", false, true),
            c("ir", true, false),
        ];
        // auto-remove off: no clock runs, an old one is dropped
        let mut m: super::Since = HashMap::from([("a".to_string(), (0, false))]);
        assert_eq!(
            super::decide(&mut m, &list, 100 * 3600, false, h, false),
            super::Round::default()
        );
        assert!(m.is_empty());
        // on: the clock starts now (not at some old time)
        let t0 = 100 * 3600;
        let r = super::decide(&mut m, &list, t0, true, h, false);
        assert!(r.warn.is_empty() && r.remove.is_empty());
        assert_eq!(m.get("a"), Some(&(t0, false)));
        assert!(!m.contains_key("ir") && !m.contains_key("b"));
        // long after with no warning yet: warned now, removed only on a later round
        let r = super::decide(&mut m, &list, t0 + 30 * 3600, true, h, false);
        assert_eq!(r.warn.len(), 1);
        assert!(r.remove.is_empty());
        let r = super::decide(&mut m, &list, t0 + 30 * 3600 + 600, true, h, false);
        assert_eq!(r.remove, vec![("a".to_string(), "A".to_string())]);
        // a server back online loses its clock
        let back = vec![c("a", false, true), c("b", false, true)];
        super::decide(&mut m, &back, t0 + 31 * 3600, true, h, false);
        assert!(m.is_empty());
        // all away at once: nothing counted
        let all = vec![c("a", false, false), c("b", false, false)];
        assert_eq!(
            super::decide(&mut m, &all, t0, true, h, false),
            super::Round::default()
        );
        assert!(m.is_empty());
    }

    #[test]
    fn an_iran_relay_without_a_location_is_still_iran() {
        let (app, dir) = test_app();
        // no location set: one is a tunnel entry (so in Iran), one has an Iran IP, one is a plain exit abroad
        app.db.set("tun_servers", r#"[{"id":"ir1","name":"Relay","token":"a"},{"id":"ir2","name":"IP","token":"b"},{"id":"de","name":"DE","token":"c"}]"#);
        crate::tunnelapi::test_set(vec![crate::tunnelapi::Tunnel {
            id: "t1".into(),
            entry: "ir1".into(),
            exit: "de".into(),
            enabled: true,
            ..Default::default()
        }]);
        app.db.set("exit_geo", r#"{"srv:ir2":{"cc":"IR"}}"#);
        let c = super::candidates(&app);
        let ir = |id: &str| c.iter().find(|x| x.0 == id).unwrap().2;
        assert!(ir("ir1") && ir("ir2") && !ir("de"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_sweep_leaves_nothing_of_a_gone_server() {
        let dir = std::env::temp_dir().join(format!("kanki-sweep-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open(dir.join("kanki.db").to_str().unwrap());
        let app = Arc::new(crate::App {
            db,
            env: HashMap::new(),
            hy2_allowed: Mutex::new(HashMap::new()),
            limits: Mutex::new(HashMap::new()),
            reported: Mutex::new(HashMap::new()),
            login_fails: Mutex::new(HashMap::new()),
            sync_lock: tokio::sync::Mutex::new(()),
            bot_alive: AtomicI64::new(0),
            http: reqwest::Client::new(),
            http_insecure: reqwest::Client::new(),
            pin_clients: Mutex::new(HashMap::new()),
        });
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online,endpoint_mode) VALUES('live','Live','a','','t',1,'panel')", &[]).unwrap();
        app.db.exec("INSERT INTO users(username,code,nodes) VALUES('u1','c1','node-dead,live'),('u2','c2','node-dead')", &[]).unwrap();
        crate::cores::all_off(&app, "node-dead");
        app.db.set("exit_geo", r#"{"node-dead":{"cc":"DE"},"live":{"cc":"TR"},"srv:gone":{"cc":"IR"},"local":{"cc":"FI"}}"#);
        let gone = super::sweep(&app);
        assert!(!gone.is_empty());
        for k in ["core_off", "exit_geo"] {
            assert!(
                !app.db.get(k).contains("node-dead"),
                "{} still names the gone node",
                k
            );
        }
        assert!(!app.db.get("exit_geo").contains("srv:gone"));
        assert!(
            app.db.get("exit_geo").contains("live") && app.db.get("exit_geo").contains("local")
        );
        let users = app.db.users();
        assert_eq!(
            users.iter().find(|u| u.username == "u1").unwrap().nodes,
            "live"
        );
        assert_eq!(
            users.iter().find(|u| u.username == "u2").unwrap().nodes,
            "local"
        );
        // a second sweep finds nothing
        assert!(super::sweep(&app).is_empty());
        // the offline clock and agent switches of gone servers go
        app.db.set(
            "offline_since",
            r#"{"node:node-dead":[1,false],"node:live":[1,false],"gone-agent":[1,true]}"#,
        );
        crate::access::set_agent_off(&app, "gone-agent", "xray", true).unwrap();
        assert!(!super::sweep(&app).is_empty());
        let s = app.db.get("offline_since");
        assert!(s.contains("node:live") && !s.contains("node-dead") && !s.contains("gone-agent"));
        assert!(crate::access::agent_off(&app, "gone-agent").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
