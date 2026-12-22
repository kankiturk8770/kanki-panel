//! Keeping the panel clean of servers that are gone: a sweep of what removed servers left behind (at
//! start and once a day). A server is removed only by the admin, never by itself (4.0).
use crate::App;
use serde_json::Value;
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

/// How long a copy of the database made by an update is kept
const UPDATE_COPY_DAYS: u64 = 14;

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
    // the copies of the database made by an update, once they are of no use any more
    for f in [crate::db::BEFORE_400, "before-update.db"] {
        let p = std::path::Path::new(&app.data_dir()).join(f);
        let old = std::fs::metadata(&p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age.as_secs() > UPDATE_COPY_DAYS * 86400);
        if old {
            crate::sys::remove(&p);
            gone.push(f.to_string());
        }
    }
    // deleted plans whose last open purchase is over
    match app.db.immediate(crate::plans::purge) {
        Ok(0) => {}
        Ok(n) => gone.push(format!("{} deleted plans", n)),
        Err(e) => eprintln!("cleanup: deleted plans: {}", e),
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
    gone.extend(forget_keys(app, &nodes, &agents));
    for g in &gone {
        eprintln!("cleanup: removed {}", g);
    }
    gone
}

/// Settings kept for one agent server: this name, then its id
const SERVER_KEYS: &[&str] = &["xray_prev_", "xray_ibprev_", "fw_guard_note_"];

/// Drops every setting named after a server that is not in the panel, its traffic history and the totals of Xray
/// inbounds that are gone; says what went
fn forget_keys(app: &App, nodes: &HashSet<String>, agents: &HashSet<String>) -> Vec<String> {
    let mut gone = vec![];
    for prefix in SERVER_KEYS {
        for k in app.db.keys_with(prefix) {
            if !agents.contains(&k[prefix.len()..]) {
                app.db.del(&k);
                gone.push(format!("setting {}", k));
            }
        }
    }
    for k in app.db.keys_with("core_ports_") {
        if !nodes.contains(&k["core_ports_".len()..]) {
            app.db.del(&k);
            gone.push(format!("setting {}", k));
        }
    }
    let history = crate::srvtraffic::forget(app, |src| match src.split_once(':') {
        Some(("a", id)) => !agents.contains(id),
        Some(("n", id)) => !nodes.contains(id),
        _ => false,
    });
    gone.extend(history.into_iter().map(|k| format!("traffic of {}", k)));
    gone.extend(crate::xray::panel::forget_inbound_totals(app));
    gone
}

/// What is left of server `id`, called `name`, in the settings and events
/// once it was taken out of the lists: called by every way of removing a server, so nothing waits for the daily sweep
pub fn forget_server(app: &App, id: &str, name: &str) {
    crate::events::forget_server(app, id);
    let (nodes, agents) = live_ids(app);
    let mut gone = forget_keys(app, &nodes, &agents);
    if crate::sync::forget_after_limit(app, name) {
        gone.push(format!("traffic after the limit on {}", name));
    }
    for g in &gone {
        eprintln!("cleanup: removed {}", g);
    }
}

pub async fn sweep_loop(app: Arc<App>) {
    loop {
        if !crate::migrate::frozen() {
            sweep(&app);
        }
        tokio::time::sleep(std::time::Duration::from_secs(86400)).await;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{atomic::AtomicI64, Arc, Mutex};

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
        // the agent switches, the counters and the notes named after a gone server go
        crate::access::set_agent_off(&app, "gone-agent", "xray", true).unwrap();
        for k in [
            "xray_prev_gone-agent",
            "xray_ibprev_gone-agent",
            "fw_guard_note_gone-agent",
            "xray_prev_local",
        ] {
            app.db.set(k, "x");
        }
        app.db
            .set("after_limit", r#"{"1":{"last":5,"src":{"Dead · hy2":7,"Dead2 · wg":3}},"2":{"last":5,"src":{"Dead · awg":1}}}"#);
        assert!(!super::sweep(&app).is_empty());
        assert!(crate::access::agent_off(&app, "gone-agent").is_empty());
        assert_eq!(app.db.keys_with("xray_prev_"), vec!["xray_prev_local"]);
        assert!(app.db.keys_with("xray_ibprev_").is_empty());
        assert!(app.db.keys_with("fw_guard_note_").is_empty());
        super::forget_server(&app, "gone", "Dead");
        assert_eq!(
            app.db.get("after_limit"),
            r#"{"1":{"last":5,"src":{"Dead2 · wg":3}}}"#
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
