//! 4.0: the panel's side of the tunnels. Tunnels run in the separate kanki-tunnel service: its controller keeps
//! them and their agents, and answers an admin API (v1, TLS with a pinned certificate, Bearer key). The panel
//! keeps a copy of what the controller says (refreshed every few seconds) so the subscription, the servers page
//! and the alerts read it without waiting on the network, and turns the admin's changes into API calls.
//!
//! An agent is linked to a panel server by its id: the server's own id, and `panel` for the panel's machine
//! ("local" in the panel).
pub mod client;
pub mod routes;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
#[cfg(not(test))]
use std::sync::RwLock;
use std::time::Duration;

/// The controller agent id of the panel's own machine
pub const PANEL_AGENT: &str = "panel";
/// How often the copy is refreshed
const REFRESH: Duration = Duration::from_secs(10);
/// An agent that synced within this many seconds is online (agents sync every 5 s)
const ONLINE_SECS: i64 = 30;
/// The agent of a server the panel no longer has goes from the controller this long after it was last heard
const STRAY_SECS: i64 = 24 * 3600;
/// A tunnel whose ping is over this is slow (an alert of its own)
pub const TUNNEL_SLOW_MS: u64 = 800;
/// The MTU kanki-tunnel gives an AmneziaWG link when none is set: on the bare line, and inside a Kanki link (4.3.1; the
/// ends of a 4.3.0 say their 1280 themselves)
const AWG_MTU: u16 = 1360;
const AWG_WRAPPED_MTU: u16 = 1500;
/// ... and a GRE link, until it was measured (`GRE_MTU` of kanki-tunnel)
const GRE_MTU: u16 = 1420;
/// How many tunnels a port is followed back through (Iran → Turkey → Germany is two)
const MAX_HOPS: usize = 8;

/// panel server id -> controller agent id
pub fn agent_id(sid: &str) -> String {
    if sid == "local" {
        PANEL_AGENT.to_string()
    } else {
        sid.to_string()
    }
}

/// controller agent id -> panel server id
pub fn server_id(agent: &str) -> String {
    if agent == PANEL_AGENT {
        "local".to_string()
    } else {
        agent.to_string()
    }
}

/// A tunnel as the controller shows it (secrets are never sent), with its ends as panel server ids
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Tunnel {
    pub id: String,
    pub name: String,
    pub entry: String,
    pub exit: String,
    pub kind: String,
    pub mode: String,
    pub transport: String,
    pub port: u16,
    pub conns: u32,
    pub tcp: Vec<String>,
    pub udp: Vec<String>,
    pub target: String,
    pub sni: String,
    pub host: String,
    pub path: String,
    pub dial: String,
    pub bind: String,
    pub frag: bool,
    pub fec: String,
    pub dup: bool,
    pub enabled: bool,
    pub created: i64,
    pub awg: Option<Value>,
    pub fwd: Option<Value>,
    /// (agent, port, udp) the tunnel holds
    pub needs: Vec<(String, u16, bool)>,
    pub carries: Carries,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Carries {
    pub tcp: Vec<(u16, u16)>,
    pub udp: Vec<(u16, u16)>,
}

/// An agent of the controller
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Agent {
    pub id: String,
    pub name: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub addr: String,
    pub enrolled: bool,
    pub seen_at: i64,
    pub seen_ip: String,
    pub version: String,
    pub join_exp: i64,
    pub created: i64,
}

impl Agent {
    /// The agent reported to the controller within `ONLINE_SECS` of `now`
    pub fn online(&self, now: i64) -> bool {
        self.seen_at > 0 && now - self.seen_at <= ONLINE_SECS
    }
}

/// One tunnel's live state: up, its two ends' reports and the controller's quality verdict
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Route {
    pub id: String,
    pub name: String,
    pub entry: String,
    pub exit: String,
    pub kind: String,
    pub transport: String,
    pub enabled: bool,
    pub up: bool,
    pub entry_status: Value,
    pub exit_status: Value,
    pub judged: Judged,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Judged {
    pub window: Option<Window>,
    pub bad: Option<bool>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default)]
#[serde(default)]
pub struct Window {
    pub n: usize,
    pub loss: f64,
    pub ping: u64,
    pub jit: f64,
    pub max: u64,
}

/// What the panel last heard from the controller
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub tunnels: Vec<Tunnel>,
    pub agents: Vec<Agent>,
    pub routes: Vec<Route>,
    /// when it was taken (0 = never)
    pub at: i64,
    /// why the last refresh failed ("" = it worked)
    pub error: String,
}

#[cfg(not(test))]
fn snap() -> &'static RwLock<Arc<Snapshot>> {
    static S: std::sync::OnceLock<RwLock<Arc<Snapshot>>> = std::sync::OnceLock::new();
    S.get_or_init(|| RwLock::new(Arc::new(Snapshot::default())))
}

/// The panel's copy of the controller's state
#[cfg(not(test))]
pub fn snapshot() -> Arc<Snapshot> {
    snap().read().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg(not(test))]
fn store(s: Snapshot) {
    *snap().write().unwrap_or_else(|e| e.into_inner()) = Arc::new(s);
}

// Tests: each test thread has its own copy (the controller is the boundary that is faked), so tests that set one
// never see another's
#[cfg(test)]
thread_local! {
    static TEST_SNAP: std::cell::RefCell<Arc<Snapshot>> = std::cell::RefCell::new(Arc::new(Snapshot::default()));
}

#[cfg(test)]
pub fn snapshot() -> Arc<Snapshot> {
    TEST_SNAP.with(|s| s.borrow().clone())
}

#[cfg(test)]
fn store(s: Snapshot) {
    TEST_SNAP.with(|x| *x.borrow_mut() = Arc::new(s));
}

/// Tests: the controller's state as this test thread sees it
#[cfg(test)]
pub fn test_set(tunnels: Vec<Tunnel>) {
    store(Snapshot {
        tunnels,
        at: 1,
        ..Default::default()
    });
}

/// Translates the controller's agent ids to panel server ids
fn to_panel(mut t: Tunnel) -> Tunnel {
    t.entry = server_id(&t.entry);
    t.exit = server_id(&t.exit);
    for n in t.needs.iter_mut() {
        n.0 = server_id(&n.0);
    }
    t
}

/// Reads everything once; the copy is replaced only by a complete answer
pub async fn refresh(app: &crate::App) -> Result<(), String> {
    let Some(c) = client::Client::of(app)? else {
        store(Snapshot::default());
        return Ok(());
    };
    let got = async {
        let tunnels: Vec<Tunnel> = c.get("/v1/tunnels").await?;
        let agents: Vec<Agent> = c.get("/v1/agents").await?;
        let mut routes: Vec<Route> = c.get("/v1/routes").await?;
        for r in routes.iter_mut() {
            r.entry = server_id(&r.entry);
            r.exit = server_id(&r.exit);
        }
        Ok::<_, String>(Snapshot {
            tunnels: tunnels.into_iter().map(to_panel).collect(),
            agents,
            routes,
            at: crate::util::now(),
            error: String::new(),
        })
    }
    .await;
    match got {
        Ok(s) => {
            forget_tunnels(app, &snapshot(), &s);
            store(s);
            Ok(())
        }
        Err(e) => {
            // the last good copy stays (a controller restart must not empty the subscription's tunnel copies)
            let mut s = (*snapshot()).clone();
            s.error = e.clone();
            store(s);
            Err(e)
        }
    }
}

/// Tunnels that were deleted, here or at the controller, take what the panel logged of them along
fn forget_tunnels(app: &crate::App, was: &Snapshot, is: &Snapshot) {
    let ids =
        |s: &Snapshot| -> HashSet<String> { s.tunnels.iter().map(|t| t.id.clone()).collect() };
    let now = ids(is);
    // the first reading after a start looks at all of them
    if was.at != 0 && ids(was).is_subset(&now) {
        return;
    }
    if let Err(e) = crate::events::keep_tunnels(app, &now) {
        eprintln!(
            "tunnel controller: the events of deleted tunnels stay: {}",
            e
        );
    }
}

fn wake_signal() -> &'static tokio::sync::Notify {
    static W: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();
    W.get_or_init(tokio::sync::Notify::new)
}

/// Asks the refresh task to read the controller and put the subscription relay's tunnel in step now, instead of
/// at its next round (the subiran settings were saved)
pub fn wake() {
    wake_signal().notify_one();
}

/// The panel server ids an agent may belong to
fn known_servers(app: &crate::App) -> HashSet<String> {
    let mut v: HashSet<String> = crate::agents::server_names(app).into_keys().collect();
    v.insert("local".into());
    v
}

/// The agents the panel once made for servers it no longer has (deleted while the controller did not answer, or
/// before the panel took them off itself), each with the tunnels that still name it. An agent somebody added at
/// the controller by hand carries no server's name and is never one of them.
fn strays<'a>(s: &'a Snapshot, known: &HashSet<String>) -> Vec<(&'a Agent, Vec<&'a Tunnel>)> {
    s.agents
        .iter()
        .filter(|a| a.reference == a.id && !known.contains(&server_id(&a.id)))
        .map(|a| {
            let on = s
                .tunnels
                .iter()
                .filter(|t| t.entry == a.id || t.exit == a.id)
                .collect();
            (a, on)
        })
        .collect()
}

/// The agents to take off the controller: the one of a server this panel deleted goes at once, with its tunnels (the
/// controller did not answer when it was deleted); any other stray only when it carries nothing and was not heard from
/// for a day
fn to_forget(app: &crate::App, s: &Snapshot, now: i64) -> Vec<String> {
    strays(s, &known_servers(app))
        .into_iter()
        .filter(|(a, on)| {
            crate::agents::was_removed(app, &server_id(&a.id))
                || (on.is_empty() && !a.online(now) && now - a.seen_at.max(a.created) > STRAY_SECS)
        })
        .map(|(a, _)| a.id.clone())
        .collect()
}

/// Takes the strays nothing uses off the controller, a day after they were last heard: each was reported as an
/// offline tunnel agent for ever. One that still has tunnels stays for the admin to decide (the tunnels page shows
/// it): a panel put back from an older backup may not know a server that is in use.
async fn sweep(app: &crate::App) -> Result<(), String> {
    let gone = to_forget(app, &snapshot(), crate::util::now());
    if gone.is_empty() {
        return Ok(());
    }
    for id in &gone {
        forget_agent(app, id).await?;
        eprintln!(
            "tunnel controller: the agent {} of a server that was deleted is gone",
            id
        );
    }
    Ok(())
}

/// Keeps the copy fresh and the Iran subscription relay's tunnel in step, for the panel's lifetime. This task is
/// the only one that changes the relay's tunnel on the controller, so two changes never race.
pub async fn refresh_loop(app: Arc<crate::App>) {
    let mut last_err = String::new();
    loop {
        let r = match refresh(&app).await {
            // a tunnel added, changed or deleted: the copy is read again so the pages show it at once
            Ok(()) => match crate::subiran::reconcile_tunnel(&app).await {
                Ok(true) => refresh(&app).await,
                Ok(false) => Ok(()),
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        };
        let r = match r {
            Ok(()) => sweep(&app).await,
            e => e,
        };
        match r {
            Ok(()) => last_err.clear(),
            // logged once per new cause, not every 10 seconds
            Err(e) if e != last_err => {
                eprintln!("tunnel controller: {}", e);
                last_err = e;
            }
            Err(_) => {}
        }
        tokio::select! {
            _ = tokio::time::sleep(REFRESH) => {}
            _ = wake_signal().notified() => {}
        }
    }
}

/// Deletes the controller's tunnels listed (`[{id, …}]`), then reads the state again. A tunnel already gone counts
/// as deleted.
pub async fn delete_tunnels(app: &crate::App, list: &[Value]) -> Result<(), String> {
    let c = client::Client::of(app)?.ok_or("no tunnel controller is set")?;
    for t in list {
        let id = t["id"].as_str().unwrap_or("");
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(format!("bad tunnel id {:?}", id));
        }
        let (code, v) = c
            .call(
                reqwest::Method::DELETE,
                &format!("/v1/tunnels/{}", id),
                None,
            )
            .await?;
        if code != 200 && code != 404 {
            return Err(client::error_of(code, &v));
        }
    }
    refresh(app).await
}

/// What an admin may set in a tunnel (the controller refuses any other field)
pub(crate) const TUNNEL_FIELDS: &[&str] = &[
    "name",
    "entry",
    "exit",
    "kind",
    "mode",
    "transport",
    "port",
    "conns",
    "tcp",
    "udp",
    "target",
    "sni",
    "host",
    "path",
    "dial",
    "bind",
    "frag",
    "fec",
    "dup",
    "enabled",
    "awg",
    "fwd",
];
/// The same for the AmneziaWG part of a tunnel (keys and numbers are the controller's)
const AWG_FIELDS: &[&str] = &[
    "port",
    "profile",
    "mtu",
    "keepalive",
    "wrap",
    "wrap_port",
    "lockdown",
    "nat_exit",
    "routes",
    "src_routes",
    "fwd_tcp",
    "fwd_udp",
    "fwd_target",
];

fn only(v: &Value, fields: &[&str]) -> Value {
    let kept = fields
        .iter()
        .filter_map(|k| {
            v.get(*k)
                .filter(|x| !x.is_null())
                .map(|x| (k.to_string(), x.clone()))
        })
        .collect();
    Value::Object(kept)
}

/// A tunnel as the controller shows it, turned into the input that saves it again with address `new` instead of `old`
fn readdressed(shown: &Value, old: &str, new: &str) -> Value {
    let mut v = only(shown, TUNNEL_FIELDS);
    if shown["awg"].is_object() {
        v["awg"] = only(&shown["awg"], AWG_FIELDS);
    }
    for k in ["dial", "sni", "host"] {
        if v[k].as_str().is_some_and(|x| x.eq_ignore_ascii_case(old)) {
            v[k] = Value::from(new);
        }
    }
    v
}

/// The tunnels that listen on server `sid` and are dialed at `addr`
pub fn dialed_at(sid: &str, addr: &str) -> Vec<Tunnel> {
    let mut v = tunnels();
    v.retain(|t| {
        let side = if t.mode == "direct" {
            &t.exit
        } else {
            &t.entry
        };
        side == sid && !addr.is_empty() && t.dial.eq_ignore_ascii_case(addr)
    });
    v
}

/// The main or CDN address of server `sid` changed: the tunnels dialed at the old one dial the new one. Gives how many
pub async fn follow_address(
    app: &crate::App,
    sid: &str,
    old: &str,
    new: &str,
) -> Result<usize, String> {
    if new.is_empty() || old.eq_ignore_ascii_case(new) {
        return Ok(0);
    }
    let list = dialed_at(sid, old);
    if list.is_empty() {
        return Ok(0);
    }
    let c = client::Client::of(app)?.ok_or("no tunnel controller is set")?;
    for t in &list {
        let path = format!("/v1/tunnels/{}", t.id);
        let (code, shown) = c.call(reqwest::Method::GET, &path, None).await?;
        if code != 200 {
            return Err(format!("{}: {}", t.name, client::error_of(code, &shown)));
        }
        let body = readdressed(&shown, old, new);
        let (code, v) = c.call(reqwest::Method::PUT, &path, Some(&body)).await?;
        if code != 200 {
            return Err(format!("{}: {}", t.name, client::error_of(code, &v)));
        }
    }
    refresh(app).await?;
    Ok(list.len())
}

/// Where server `sid`'s agent is deleted at the controller. The agent of a server the panel no longer has goes with its
/// tunnels (nothing else in the panel can reach them any more); any other must have none
fn agent_path(app: &crate::App, sid: &str) -> String {
    let with = if routes::known_server(app, sid) {
        ""
    } else {
        "?tunnels=1"
    };
    format!("/v1/agents/{}{}", agent_id(sid), with)
}

/// Takes server `sid`'s agent off the controller (one it does not know counts as gone); nothing to do without a
/// controller
pub async fn forget_agent(app: &crate::App, sid: &str) -> Result<(), String> {
    let Some(c) = client::Client::of(app)? else {
        return Ok(());
    };
    let known = snapshot().agents.iter().any(|a| a.id == agent_id(sid));
    if sid == "local" || !known {
        return Ok(());
    }
    let (code, v) = c
        .call(reqwest::Method::DELETE, &agent_path(app, sid), None)
        .await?;
    if code != 200 && code != 204 && code != 404 {
        return Err(client::error_of(code, &v));
    }
    refresh(app).await
}

// ------------------------------------------------------------------ what the rest of the panel reads

/// Every tunnel (ends as panel server ids)
pub fn tunnels() -> Vec<Tunnel> {
    snapshot().tunnels.clone()
}

fn carried(t: &Tunnel, tcp: bool) -> &[(u16, u16)] {
    if tcp {
        &t.carries.tcp
    } else {
        &t.carries.udp
    }
}

/// The enabled tunnels that carry ports from one server to the next
fn port_tunnels(s: &Snapshot) -> Vec<&Tunnel> {
    s.tunnels
        .iter()
        .filter(|t| t.enabled && !(t.carries.tcp.is_empty() && t.carries.udp.is_empty()))
        .collect()
}

/// Follows TCP or UDP `port` of server `sid` back through the tunnels that bring it there: [(sid, port), (the
/// previous server, its port), …]. A loop of tunnels stops where it started.
fn walk_back(list: &[&Tunnel], sid: &str, port: u16, tcp: bool) -> Vec<(String, u16)> {
    let mut back = vec![(sid.to_string(), port)];
    for _ in 0..MAX_HOPS {
        let Some((cur, p)) = back.last().cloned() else {
            break;
        };
        let prev = list.iter().find_map(|t| {
            (t.exit == cur && !back.iter().any(|(s, _)| *s == t.entry))
                .then(|| {
                    carried(t, tcp)
                        .iter()
                        .find(|(_, b)| *b == p)
                        .map(|(a, _)| (t.entry.clone(), *a))
                })
                .flatten()
        });
        match prev {
            Some(x) => back.push(x),
            None => break,
        }
    }
    back
}

/// The first entry of the tunnels that bring TCP or UDP `port` to server `sid`, and the port there
pub fn port_entry(sid: &str, port: u16, tcp: bool) -> Option<(String, u16)> {
    port_entry_in(&snapshot(), sid, port, tcp)
}

fn port_entry_in(s: &Snapshot, sid: &str, port: u16, tcp: bool) -> Option<(String, u16)> {
    let back = walk_back(&port_tunnels(s), sid, port, tcp);
    (back.len() > 1).then(|| back.last().cloned()).flatten()
}

/// `port_entry`, preferring routes whose first entry `is_host` says is the asked address: when Iran-1 and Iran-2
/// both carry the port here, each may give it another port. An address that was asked for and carries nothing
/// here gives None (never some other Iran server's tunnel).
pub fn port_entry_at(
    sid: &str,
    port: u16,
    tcp: bool,
    asked: bool,
    is_host: &dyn Fn(&str) -> bool,
) -> Option<(String, u16)> {
    port_entry_at_in(&snapshot(), sid, port, tcp, asked, is_host)
}

fn port_entry_at_in(
    s: &Snapshot,
    sid: &str,
    port: u16,
    tcp: bool,
    asked: bool,
    is_host: &dyn Fn(&str) -> bool,
) -> Option<(String, u16)> {
    let list = port_tunnels(s);
    for t in list.iter().filter(|t| t.exit == sid) {
        let Some((a, _)) = carried(t, tcp).iter().find(|(_, b)| *b == port).copied() else {
            continue;
        };
        let first = walk_back(&list, &t.entry, a, tcp)
            .pop()
            .unwrap_or_else(|| (t.entry.clone(), a));
        if is_host(&first.0) {
            return Some(first);
        }
    }
    if asked {
        return None;
    }
    port_entry_in(s, sid, port, tcp)
}

/// The largest packet tunnel `t` takes whole: what its two ends say their interface has now, else what an AmneziaWG
/// link is set to or a GRE link starts with. None = it has no interface (a Kanki link cuts and joins by itself, NAT adds
/// nothing).
fn mtu_of(s: &Snapshot, t: &Tunnel) -> Option<u16> {
    let known = |v: &Value| v.as_u64().and_then(|m| u16::try_from(m).ok());
    let told = |end: &Value| known(&end["mtu"]).filter(|m| *m > 0);
    let now = route_of(s, &t.id).and_then(|r| {
        let ends = [told(&r.entry_status), told(&r.exit_status)];
        ends.into_iter().flatten().min()
    });
    let set = || {
        let a = t.awg.as_ref()?;
        let default = if a["wrap"].as_bool() == Some(true) {
            AWG_WRAPPED_MTU
        } else {
            AWG_MTU
        };
        Some(known(&a["mtu"]).filter(|m| *m > 0).unwrap_or(default))
    };
    let gre = || {
        let link = t.kind == "fwd" && t.entry != t.exit;
        (link && t.fwd.as_ref()?["mode"] == "gre").then_some(GRE_MTU)
    };
    now.or_else(set).or_else(gre)
}

/// The narrowest of the tunnels that bring TCP or UDP `port` to server `sid`, whichever of them a user comes through:
/// (the largest packet it takes whole, its name). None = none of them has a limit of its own.
pub fn narrowest(sid: &str, port: u16, tcp: bool) -> Option<(u16, String)> {
    narrowest_in(&snapshot(), sid, port, tcp)
}

fn narrowest_in(s: &Snapshot, sid: &str, port: u16, tcp: bool) -> Option<(u16, String)> {
    let list = port_tunnels(s);
    // every (server, port) the packets may come through, each once
    let mut at = vec![(sid.to_string(), port)];
    let mut least: Option<(u16, String)> = None;
    let mut i = 0;
    while let Some((cur, p)) = at.get(i).cloned() {
        i += 1;
        for t in list.iter().filter(|t| t.exit == cur) {
            let from: Vec<u16> = carried(t, tcp)
                .iter()
                .filter(|(_, b)| *b == p)
                .map(|(a, _)| *a)
                .collect();
            if from.is_empty() {
                continue;
            }
            if let Some(m) = mtu_of(s, t).filter(|m| least.as_ref().is_none_or(|l| *m < l.0)) {
                least = Some((m, t.name.clone()));
            }
            for a in from {
                let before = (t.entry.clone(), a);
                if !at.contains(&before) {
                    at.push(before);
                }
            }
        }
    }
    least
}

/// The enabled tunnel that brings TCP or UDP `port` to server `sid` (its name), if one does: a VPN port it carries
/// cannot move until the tunnel is changed on the controller
pub fn carried_to(sid: &str, port: u16, tcp: bool) -> Option<String> {
    carried_to_in(&snapshot(), sid, port, tcp)
}

fn carried_to_in(s: &Snapshot, sid: &str, port: u16, tcp: bool) -> Option<String> {
    port_tunnels(s)
        .into_iter()
        .find(|t| t.exit == sid && carried(t, tcp).iter().any(|(_, b)| *b == port))
        .map(|t| t.name.clone())
}

/// Some port tunnel ends at server `sid`: it carries only the ports its tunnels list
pub fn has_port_tunnels(sid: &str) -> bool {
    port_tunnels(&snapshot()).iter().any(|t| t.exit == sid)
}

/// Some tunnel starts at server `sid`
pub fn has_entry(sid: &str) -> bool {
    snapshot().tunnels.iter().any(|t| t.entry == sid)
}

/// The first server of the tunnels (or the route) that end at server `sid` ("" = none ends there)
pub fn first_entry(sid: &str) -> String {
    first_entry_in(&snapshot(), sid)
}

fn first_entry_in(s: &Snapshot, sid: &str) -> String {
    let list = port_tunnels(s);
    let mut cur = sid.to_string();
    let mut seen = vec![cur.clone()];
    for _ in 0..MAX_HOPS {
        match list
            .iter()
            .find(|t| t.exit == cur && !seen.contains(&t.entry))
        {
            Some(t) => {
                cur = t.entry.clone();
                seen.push(cur.clone());
            }
            None => break,
        }
    }
    if cur == sid {
        String::new()
    } else {
        cur
    }
}

fn route_of<'a>(s: &'a Snapshot, id: &str) -> Option<&'a Route> {
    s.routes.iter().find(|r| r.id == id)
}

/// (key, display name, ok, detail) for the bot's alerts: each tunnel agent online, each tunnel up (judged only
/// while both its ends report), its ping, and its path quality (the controller's verdict)
pub fn health(
    app: &crate::App,
    offline_nodes: &std::collections::HashSet<String>,
) -> Vec<(String, String, bool, String)> {
    health_in(app, &snapshot(), offline_nodes, crate::util::now())
}

fn health_in(
    app: &crate::App,
    s: &Snapshot,
    offline_nodes: &std::collections::HashSet<String>,
    now: i64,
) -> Vec<(String, String, bool, String)> {
    if s.at == 0 {
        return vec![];
    }
    let online = |sid: &str| {
        let id = agent_id(sid);
        s.agents.iter().any(|a| a.id == id && a.online(now))
    };
    let names = crate::agents::server_names(app);
    let name = |sid: &str| names.get(sid).cloned().unwrap_or_else(|| sid.to_string());
    let node_of: HashMap<String, String> = crate::agents::servers(app)
        .into_iter()
        .map(|x| (x.id, x.node))
        .collect();
    let mut out = vec![];
    let known = known_servers(app);
    // only the panel's own servers: an agent of a server that was deleted is nobody's fault to report
    for a in s
        .agents
        .iter()
        .filter(|a| a.enrolled && known.contains(&server_id(&a.id)))
    {
        let sid = server_id(&a.id);
        let node = node_of.get(&sid).cloned().unwrap_or_default();
        // a VPN server that is down itself: its own alert says it once
        if !node.is_empty() && offline_nodes.contains(&node) {
            continue;
        }
        out.push((
            format!("ts:{}", a.id),
            format!("ایجنت تانل {}", name(&sid)),
            a.online(now),
            node,
        ));
    }
    for t in s.tunnels.iter().filter(|t| t.enabled) {
        if !online(&t.entry) || !online(&t.exit) {
            continue;
        }
        let Some(r) = route_of(s, &t.id) else {
            continue;
        };
        out.push((
            format!("tu:{}", t.id),
            format!("تانل {}", t.name),
            r.up,
            String::new(),
        ));
        if let (true, Some(w)) = (r.up, r.judged.window) {
            if w.ping > 0 {
                out.push((
                    format!("tp:{}", t.id),
                    format!("تانل {}", t.name),
                    w.ping < TUNNEL_SLOW_MS,
                    w.ping.to_string(),
                ));
            }
            if let Some(bad) = r.judged.bad {
                out.push((
                    format!("pq:{}", t.id),
                    format!("مسیر {}", t.name),
                    !bad,
                    format!(
                        "ping {} ms · loss {}% · jitter {} ms",
                        w.ping, w.loss, w.jit
                    ),
                ));
            }
        }
    }
    out
}

/// Path alerts («مسیر … پر افت شده») on or off (setting `path_alerts`, on unless "0")
pub fn alerts_on(app: &crate::App) -> bool {
    app.db.get("path_alerts") != "0"
}

#[cfg(test)]
mod tests;
