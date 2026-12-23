//! A server's removal, step by step, until it says it is gone
use super::*;

/// One server's part of a removal: "tunnel" (it stops the tunnel and closes its ports), "server"
/// (its agent removes everything Kanki installed and uninstalls itself) or "node" (the VPN part:
/// its services, their ports and its agent). state: wait, done; a server not heard from is shown "off".
#[derive(Serialize, Clone, Debug)]
pub(crate) struct Step {
    pub server: String,
    pub name: String,
    pub what: String,
    pub tunnel: String,
    pub state: String,
    /// the last time the server was heard from (0 = never)
    pub(super) ping: i64,
    pub(super) gone: u32,
}

#[derive(Serialize, Clone, Debug)]
pub(crate) struct Removal {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub at: i64,
    pub steps: Vec<Step>,
}

pub(super) fn removals() -> &'static Mutex<HashMap<String, Removal>> {
    static R: OnceLock<Mutex<HashMap<String, Removal>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A server's name and when it was last heard from, for a step
pub(crate) fn step(app: &App, server: &str, what: &str, tunnel: &str) -> Step {
    let name = if server == "local" {
        local_name(app)
    } else {
        servers(app)
            .into_iter()
            .find(|s| s.id == server)
            .map(|s| s.name)
            .unwrap_or_else(|| server.to_string())
    };
    let ping = seen()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(server)
        .map(|x| x.at)
        .unwrap_or(0);
    // the panel server stops its own Xray / DNS right away
    let state = if server == "local" && what == "xray" {
        "done"
    } else {
        "wait"
    };
    Step {
        server: server.into(),
        name,
        what: what.into(),
        tunnel: tunnel.into(),
        state: state.into(),
        ping,
        gone: 0,
    }
}

/// A step whose server is not a tunnel server (a VPN node): the caller sets its state
pub(crate) fn node_step(id: &str, name: &str) -> Step {
    Step {
        server: format!("node:{}", id),
        name: name.into(),
        what: "node".into(),
        tunnel: String::new(),
        state: "wait".into(),
        ping: now(),
        gone: 0,
    }
}

/// Starts following a removal; the id is given to the admin page, which asks how far it got
pub(crate) fn track(kind: &str, name: &str, steps: Vec<Step>) -> String {
    let id = rand_token(12);
    let mut r = removals().lock().unwrap_or_else(|e| e.into_inner());
    // an hour is long enough to look at it
    r.retain(|_, x| now() - x.at < 3600);
    r.insert(
        id.clone(),
        Removal {
            id: id.clone(),
            kind: kind.into(),
            name: name.into(),
            at: now(),
            steps,
        },
    );
    id
}

/// A server reported what it runs: Xray, when it stopped, is done
pub(super) fn note_report(server: &str, xray_on: bool) {
    let mut r = removals().lock().unwrap_or_else(|e| e.into_inner());
    for x in r.values_mut() {
        for s in x.steps.iter_mut().filter(|s| s.server == server) {
            let left = match s.what.as_str() {
                "xray" => xray_on,
                _ => continue,
            };
            s.ping = now();
            if s.state != "done" && !left {
                s.state = "done".into();
            }
        }
    }
}

/// The servers deleted in this panel (id -> when), kept 60 days. Only these are told "gone" (and so
/// uninstall themselves): a server this panel simply does not know (a fresh install in the middle of a
/// move, a restore of an older backup, another panel) is left running.
pub(super) fn removed_ids(app: &App) -> std::collections::HashMap<String, i64> {
    serde_json::from_str(&app.db.get("tun_removed")).unwrap_or_default()
}

pub(super) fn mark_removed(app: &App, id: &str, token: &str) {
    let mut m = removed_ids(app);
    m.retain(|_, t| now() - *t < 60 * 86400);
    m.insert(id.to_string(), now());
    app.db.set(
        "tun_removed",
        &serde_json::to_string(&m).unwrap_or_else(|_| "{}".into()),
    );
    // 3.69: its token is kept as long (sealed at rest), so the «gone» answer can be signed: an agent that knows the
    // panel signs uninstalls itself only on a signed one, never on one a man in the middle made up
    let mut t: std::collections::HashMap<String, String> =
        serde_json::from_str(&app.db.get("tun_removed_tok")).unwrap_or_default();
    t.retain(|k, _| m.contains_key(k));
    t.insert(id.to_string(), token.to_string());
    app.db.set(
        "tun_removed_tok",
        &serde_json::to_string(&t).unwrap_or_else(|_| "{}".into()),
    );
}

/// The token a removed server had (to sign the «gone» answer with)
pub(super) fn removed_token(app: &App, id: &str) -> Option<String> {
    let t: std::collections::HashMap<String, String> =
        serde_json::from_str(&app.db.get("tun_removed_tok")).unwrap_or_default();
    t.get(id).cloned().filter(|x| !x.is_empty())
}

pub(crate) fn was_removed(app: &App, id: &str) -> bool {
    removed_ids(app).contains_key(id)
}

/// A removed server asked again: after three answers its agent removes everything and uninstalls
pub(super) fn note_gone(server: &str) {
    let mut r = removals().lock().unwrap_or_else(|e| e.into_inner());
    for x in r.values_mut() {
        for s in x
            .steps
            .iter_mut()
            .filter(|s| s.server == server && s.what == "server")
        {
            s.ping = now();
            s.gone += 1;
            if s.gone >= 3 {
                s.state = "done".into();
            }
        }
    }
}

/// Sets the state of a node's step in every removal that waits on it
pub(crate) fn note_node(id: &str, state: &str) {
    let key = format!("node:{}", id);
    let mut r = removals().lock().unwrap_or_else(|e| e.into_inner());
    for x in r.values_mut() {
        for s in x
            .steps
            .iter_mut()
            .filter(|s| s.server == key && s.state != "done")
        {
            s.state = state.into();
            s.ping = now();
        }
    }
}

/// How far a removal got; a step whose server was not heard from for 30 seconds is "off" (it is done
/// when the server comes back: the tunnel is not in its list any more, a removed server is told so)
pub(crate) fn removal(id: &str) -> Option<Removal> {
    let mut x = removals()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id)
        .cloned()?;
    for s in x.steps.iter_mut() {
        if s.state != "done" && s.what != "node" && now() - s.ping > 30 {
            s.state = "off".into();
        }
    }
    Some(x)
}

pub(super) async fn removal_get(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    match removal(&id) {
        Some(x) => Json(json!(x)).into_response(),
        None => err(StatusCode::NOT_FOUND, "unknown removal"),
    }
}

/// 4.0: the tunnels of the panel's old engine (with their tokens and keys) are not kept: tunnels live on the
/// kanki-tunnel controller now
pub fn forget_old_tunnels(app: &App) {
    if app.db.get("tun_list").is_empty() {
        return;
    }
    match app.db.exec("DELETE FROM settings WHERE k='tun_list'", &[]) {
        Ok(_) => eprintln!(
            "tunnels: the old engine's tunnel list is removed (tunnels live on kanki-tunnel now)"
        ),
        Err(e) => eprintln!("tunnels: the old tunnel list could not be removed: {}", e),
    }
}
