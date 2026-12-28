//! Keeping the panel clean of servers that are gone: a sweep of what removed servers left behind (at
//! start and once a day). A server is removed only by the admin, never by itself (4.0).
use crate::agents::TServer;
use crate::db::Node;
use crate::App;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The servers the panel has now. Read whole or not at all: a list that cannot be read must never look like «no
/// server», or everything of every server would go
struct Live {
    nodes: Vec<Node>,
    agents: Vec<TServer>,
}

impl Live {
    fn read(app: &App) -> Result<Live, String> {
        Ok(Live {
            nodes: app.db.read_nodes()?,
            agents: crate::agents::read_servers(app)?,
        })
    }

    fn node(&self, id: &str) -> bool {
        id == "local" || self.nodes.iter().any(|n| n.id == id)
    }

    fn agent(&self, id: &str) -> bool {
        id == "local" || self.agents.iter().any(|s| s.id == id)
    }

    /// A key of the Servers page: an agent server's id, or "node:<id>" (a node's bare id is taken too)
    fn key(&self, key: &str) -> bool {
        match key.strip_prefix("node:") {
            Some(id) => self.node(id),
            None => self.agent(key) || self.node(key),
        }
    }

    /// Does the server `key` have its VPN part?
    fn vpn(&self, key: &str) -> bool {
        self.agents
            .iter()
            .find(|s| s.id == key)
            .is_none_or(|s| !s.node.is_empty() && self.node(&s.node))
    }

    fn name(&self, name: &str) -> bool {
        self.nodes.iter().any(|n| n.name == name) || self.agents.iter().any(|s| s.name == name)
    }

    /// Every address that leads to one of these servers or to the panel
    fn hosts(&self, app: &App) -> HashSet<String> {
        let env = |k: &str| app.env.get(k).cloned().unwrap_or_default();
        let mut v = vec![
            env("DOMAIN"),
            env("ENDPOINT"),
            app.db.get("sub_domain"),
            crate::agents::host_of(app, "local"),
            crate::agents::cdn_of(app, "local"),
            crate::xray::panel::typed_address(app, "local"),
            exit_ip(app, "local"),
        ];
        for n in &self.nodes {
            v.extend(node_hosts(app, n));
        }
        for s in &self.agents {
            v.extend(agent_hosts(app, s));
        }
        clean_hosts(v)
    }
}

fn exit_ip(app: &App, key: &str) -> String {
    crate::exitgeo::fields(app, key)["exit_ip"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn node_hosts(app: &App, n: &Node) -> Vec<String> {
    vec![n.address.clone(), exit_ip(app, &n.id)]
}

fn agent_hosts(app: &App, s: &TServer) -> Vec<String> {
    vec![
        s.addr.clone(),
        s.domain.clone(),
        s.cdn.clone(),
        crate::agents::seen_ip(&s.id).unwrap_or_default(),
        crate::xray::panel::typed_address(app, &s.id),
        exit_ip(app, &crate::exitgeo::srv_key(&s.id)),
        exit_ip(app, &crate::exitgeo::xray_key(&s.id)),
    ]
}

/// A name or IP as it is compared: no scheme, no port, no last dot, lower case
fn clean_host(h: &str) -> String {
    crate::api::host_part(h)
        .trim_matches('.')
        .to_ascii_lowercase()
}

fn clean_hosts(v: Vec<String>) -> HashSet<String> {
    v.iter()
        .map(|h| clean_host(h))
        .filter(|h| !h.is_empty())
        .collect()
}

/// A server that leaves the panel, as it was known: read before it is taken out of the lists (`Gone::of`), handed to
/// `forget_server` after
#[derive(Default)]
pub struct Gone {
    /// its agent's id and its node's id ("" = it had none)
    agent: String,
    node: String,
    names: Vec<String>,
    /// every address that led to it
    hosts: HashSet<String>,
}

/// One thing the panel kept of a server, and how many of it
#[derive(serde::Serialize, Clone, Debug, PartialEq)]
pub struct Part {
    pub what: &'static str,
    pub n: usize,
}

impl Gone {
    /// What the panel has of this server now. Read before and after a deletion, the difference is what the admin is told
    pub fn parts(&self, app: &App) -> Vec<Part> {
        let agent = |id: &str| !id.is_empty() && id == self.agent;
        let count = |yes: bool| usize::from(yes);
        let on_it = |nodes: &str| nodes.split(',').any(|n| n.trim() == self.node);
        let users = if self.node.is_empty() {
            0
        } else {
            let all = app.db.users();
            all.iter().filter(|u| on_it(&u.nodes)).count()
        };
        [
            (
                "agent",
                count(crate::agents::servers(app).iter().any(|s| agent(&s.id))),
            ),
            (
                "vpn",
                count(!self.node.is_empty() && app.db.node(&self.node).is_some()),
            ),
            (
                "xray",
                crate::xray::panel::settings(app)
                    .inbounds
                    .iter()
                    .filter(|i| agent(&i.server))
                    .count(),
            ),
            ("users", users),
            ("relay", count(agent(&crate::subiran::settings(app).server))),
        ]
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(what, n)| Part { what, n })
        .collect()
    }

    /// The server `key` of the Servers page (an agent server's id, or "node:<id>")
    pub fn of(app: &App, key: &str) -> Gone {
        let mut g = Gone::default();
        let mut hosts = vec![];
        if let Some(nid) = key.strip_prefix("node:") {
            g.node = nid.to_string();
        } else {
            g.agent = key.to_string();
            if let Some(s) = crate::agents::servers(app)
                .into_iter()
                .find(|s| s.id == key)
            {
                hosts.extend(agent_hosts(app, &s));
                g.names.push(s.name);
                g.node = s.node;
            }
        }
        if let Some(n) = app.db.node(&g.node) {
            hosts.extend(node_hosts(app, &n));
            g.names.push(n.name);
        }
        g.hosts = clean_hosts(hosts);
        g
    }

    /// An agent server that is out of the lists already, by its id alone
    pub fn agent(id: &str) -> Gone {
        Gone {
            agent: id.to_string(),
            ..Default::default()
        }
    }
}

/// How long a copy of the database made by an update is kept
const UPDATE_COPY_DAYS: u64 = 14;

/// Removes every setting that names a server that no longer exists (left by deletes of older versions
/// or by a delete that did not reach every part) and says what it removed. Cheap; run at start and daily.
pub fn sweep(app: &App) -> Vec<String> {
    let mut gone: Vec<String> = vec![];
    // versions before 4.6.3 kept the address and the key of a deleted server that was off, to ask it again
    app.db.del("nodes_leftover");
    // apps of users that stopped using them (a bound device stays, see devices.rs)
    crate::devices::prune(app);
    // hidden plan rows (upgrade invoices, custom purchases) nothing bought: an old quote is never paid
    match crate::upgrade::prune(&app.db, crate::util::now()) {
        Ok(0) => {}
        Ok(n) => gone.push(format!("{} unused invoice plans", n)),
        Err(e) => eprintln!("cleanup: unused invoice plans: {}", e),
    }
    // the copies of the database made by an update, once they are of no use any more
    // (the one of 4.0 goes at once: nothing goes back that far any more)
    for (f, days) in [("before-4.0.db", 0), ("before-update.db", UPDATE_COPY_DAYS)] {
        let p = std::path::Path::new(&app.data_dir()).join(f);
        let old = std::fs::metadata(&p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age.as_secs() > days * 86400);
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
    for g in &gone {
        eprintln!("cleanup: removed {}", g);
    }
    gone.extend(tidy(app));
    gone
}

/// The log says how much went, not what: a deleted server is not named there again
fn say(gone: &[String]) {
    if !gone.is_empty() {
        eprintln!(
            "cleanup: {} entries of what was deleted removed",
            gone.len()
        );
    }
}

/// Everything the panel keeps by a server's id: what belongs to none of the servers in `live` goes; says what went.
/// The one list of these places: the daily sweep and every way of deleting a server use it. `ips`: the addresses only the
/// server that is being deleted had
fn forget_gone(app: &App, live: &Live, ips: &HashSet<String>) -> Vec<String> {
    let mut gone: Vec<String> = vec![];
    // per node settings
    for id in crate::cores::load(app)
        .into_keys()
        .filter(|id| !live.node(id))
    {
        crate::cores::forget(app, &id);
        gone.push(format!("core switches {}", id));
    }
    // the second config of servers ("node:<id>", an agent server id or "local")
    for key in crate::twin::all(app).into_keys().filter(|k| !live.key(k)) {
        crate::twin::forget(app, &key);
        gone.push(format!("tunnel name {}", key));
    }
    // the exit country of servers ("<node id>", "srv:<id>", "xray:<id>")
    let geo: Vec<String> = serde_json::from_str::<HashMap<String, Value>>(&app.db.get("exit_geo"))
        .map(|m| m.into_keys().collect())
        .unwrap_or_default();
    let dead_geo: Vec<String> = geo
        .into_iter()
        .filter(|k| match k.split_once(':') {
            Some(("srv", id)) | Some(("xray", id)) => !live.agent(id),
            Some(_) => false,
            None => !live.node(k),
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
        let keep: Vec<&str> = list.iter().copied().filter(|x| live.node(x)).collect();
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
        .filter(|id| !live.agent(id))
    {
        crate::access::forget_agent(app, &sid);
        gone.push(format!("agent switches {}", sid));
    }
    gone.extend(
        crate::direct::keep(app, |id| live.node(id))
            .into_iter()
            .map(|l| format!("the direct name {}", l)),
    );
    gone.extend(crate::xray::panel::keep_servers(app, |id| live.agent(id)));
    if let Some(id) = crate::subiran::keep_server(app, |id| live.agent(id)) {
        gone.push(format!("the subscription link through {}", id));
    }
    for id in crate::agents::upkeep::keep_orders(app, |id| live.key(id))
        .into_iter()
        .chain(crate::agents::keep_update_orders(app, |id| live.key(id)))
    {
        gone.push(format!("the orders for {}", id));
    }
    gone.extend(forget_keys(app, live));
    // certificates and signing state are kept by a node's id and address; a node that was just deleted and is still
    // being asked to remove itself needs its own a little longer
    let mut known: HashSet<String> = crate::api::leaving_keys();
    for n in &live.nodes {
        known.extend([n.id.clone(), n.address.clone()]);
    }
    match crate::pin::keep_nodes(app, &known) {
        0 => {}
        n => gone.push(format!("{} certificate pins", n)),
    }
    match crate::events::keep_only(app, |key| live.key(key), |key| live.vpn(key)) {
        Ok(0) => {}
        Ok(n) => gone.push(format!("{} events", n)),
        Err(e) => eprintln!("cleanup: the events of deleted servers stay: {}", e),
    }
    match app.db.immediate(|c| {
        crate::auth::forget_servers(c, |k| live.key(k), |ip| ips.contains(ip))
            .map_err(|e| e.to_string())
    }) {
        Ok(0) => {}
        Ok(n) => gone.push(format!("the server in {} rows of the history", n)),
        Err(e) => eprintln!(
            "cleanup: deleted servers are still named in the history: {}",
            e
        ),
    }
    gone
}

/// The path of a request as the history keeps it: without the id of a server that is not in the panel (any more)
pub fn unnamed(app: &App, path: String) -> String {
    let id_there = crate::auth::unnamed(&path, |_| false).is_some();
    match id_there.then(|| Live::read(app)) {
        Some(Ok(live)) => crate::auth::unnamed(&path, |k| live.key(k)).unwrap_or(path),
        // the lists cannot be read now: the daily sweep does it
        Some(Err(e)) => {
            eprintln!(
                "cleanup: the history names the server as it was asked: {}",
                e
            );
            path
        }
        None => path,
    }
}

/// Settings kept for one agent server: this name, then its id
const SERVER_KEYS: &[&str] = &["xray_prev_", "xray_ibprev_", "fw_guard_note_"];
/// … and for one node
const NODE_KEYS: &[&str] = &["core_ports_", "hy2_prev_", "drain_keep:"];

/// Drops every setting named after a server that is not in the panel, its traffic history and the totals of Xray
/// inbounds that are gone; says what went
fn forget_keys(app: &App, live: &Live) -> Vec<String> {
    let mut gone = vec![];
    for prefix in SERVER_KEYS {
        for k in app.db.keys_with(prefix) {
            if !live.agent(&k[prefix.len()..]) {
                app.db.del(&k);
                gone.push(format!("setting {}", k));
            }
        }
    }
    for prefix in NODE_KEYS {
        for k in app.db.keys_with(prefix) {
            if !live.node(&k[prefix.len()..]) {
                app.db.del(&k);
                gone.push(format!("setting {}", k));
            }
        }
    }
    let history = crate::srvtraffic::forget(app, |src| match src.split_once(':') {
        Some(("a", id)) => !live.agent(id),
        Some(("n", id)) => !live.node(id),
        _ => false,
    });
    gone.extend(history.into_iter().map(|k| format!("traffic of {}", k)));
    gone.extend(crate::xray::panel::forget_inbound_totals(app));
    gone
}

/// What is kept for servers, or parts of them (an Xray, an inbound), that are not in the panel any more goes now; says
/// what went
pub fn tidy(app: &App) -> Vec<String> {
    match Live::read(app) {
        Ok(live) => {
            let gone = forget_gone(app, &live, &HashSet::new());
            say(&gone);
            gone
        }
        Err(e) => {
            eprintln!("cleanup: nothing of deleted servers is removed now: {}", e);
            vec![]
        }
    }
}

/// A server was taken out of the lists: nothing of it stays, not in the settings, the memory, the events or the addresses
/// others were given. Every way of deleting a server ends here, so nothing waits for the daily sweep
pub fn forget_server(app: &App, gone: &Gone) {
    let live = match Live::read(app) {
        Ok(l) => l,
        Err(e) => {
            eprintln!(
                "cleanup: what a deleted server left goes with the next sweep: {}",
                e
            );
            return;
        }
    };
    if !gone.agent.is_empty() && !live.agent(&gone.agent) {
        crate::agents::forget_memory(&gone.agent);
        crate::xray::panel::forget_reports(&gone.agent);
        crate::subiran::forget_status(&gone.agent);
    }
    if !gone.node.is_empty() && !live.node(&gone.node) {
        crate::live::forget(&gone.node);
    }
    let here = live.hosts(app);
    let ips = gone.hosts.difference(&here).cloned().collect();
    let mut out = forget_gone(app, &live, &ips);
    for name in gone.names.iter().filter(|n| !live.name(n)) {
        if crate::sync::forget_after_limit(app, name) {
            out.push(format!("traffic after the limit on {}", name));
        }
    }
    say(&out);
    leave_addresses(app, gone, &live, &here);
}

/// The addresses users dial must not lead to a server that is gone (its domain ends sooner or later: every config with it
/// is dead, and looking it up says «no such name» for ever). What pointed at it points at the server itself again. An
/// address a server that is still here uses, or that resolves to one, is left alone
fn leave_addresses(app: &App, gone: &Gone, live: &Live, here: &HashSet<String>) {
    if gone.hosts.is_empty() {
        return;
    }
    let dead = |address: &str| {
        let host = clean_host(address);
        if host.is_empty() || here.contains(&host) {
            return false;
        }
        let ips = crate::direct::addrs_of(&address.trim().to_ascii_lowercase()).unwrap_or_default();
        !ips.iter().any(|ip| here.contains(ip))
            && (gone.hosts.contains(&host) || ips.iter().any(|ip| gone.hosts.contains(ip)))
    };
    // the servers whose configs changed by this: the admin reads it in the panel's events
    let mut changed: std::collections::BTreeSet<String> = Default::default();
    for n in live
        .nodes
        .iter()
        .filter(|n| n.endpoint_mode != "panel" && dead(&n.endpoint))
    {
        // the panel server follows the panel's own address, another one is reached where the panel reaches it
        let (own, mode) = if n.id == "local" {
            (String::new(), "panel")
        } else {
            (crate::exitgeo::host_of_url(&n.address), "custom")
        };
        match app.db.exec(
            "UPDATE nodes SET endpoint=?1, endpoint_mode=?2 WHERE id=?3",
            &[&own, &mode, &n.id],
        ) {
            Ok(_) => {
                changed.insert(crate::twin::key_of_node(app, &n.id));
            }
            Err(e) => eprintln!("cleanup: the address of {} not changed: {}", n.name, e),
        }
    }
    if dead(&app.db.get("endpoint")) {
        app.db.del("endpoint");
        changed.insert("local".into());
    }
    changed.extend(crate::xray::panel::leave_hosts(app, dead));
    for sid in &changed {
        crate::events::did(app, sid, "own_address");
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
#[path = "cleanup_tests.rs"]
mod tests;
