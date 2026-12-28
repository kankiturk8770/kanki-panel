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
    }
}

/// Starts following a removal; the id is given to the admin page, which asks how far it got
pub(crate) fn track(kind: &str, name: &str, steps: Vec<Step>) -> String {
    let id = rand_token(12);
    drop_old_removals();
    let mut r = removals().lock().unwrap_or_else(|e| e.into_inner());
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

/// How long a deletion is under way, for the server's agent and for its VPN part: long enough for a line that was cut
/// for a moment. Then nothing of the server is kept: deleted is deleted, also when it was off (4.6.3; it was
/// remembered for 60 days, in case it came back)
pub(crate) const REMOVED_SECS: i64 = 15 * 60;
/// After this many «gone» answers in a row its agent removes everything and uninstalls
const TOLD: u32 = 3;

/// The servers whose deletion is under way (id -> when, `REMOVED_SECS`). Only these are told "gone" (and so
/// uninstall themselves): a server this panel simply does not know (a fresh install in the middle of a
/// move, a restore of an older backup, another panel) is left running.
pub(super) fn removed_ids(app: &App) -> std::collections::HashMap<String, i64> {
    serde_json::from_str(&app.db.get("tun_removed")).unwrap_or_default()
}

/// Held around every read-change-write of the two settings below
fn removed_edit() -> std::sync::MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

fn removed_tokens(app: &App) -> std::collections::HashMap<String, String> {
    serde_json::from_str(&app.db.get("tun_removed_tok")).unwrap_or_default()
}

fn save_removed(
    app: &App,
    m: &std::collections::HashMap<String, i64>,
    mut tokens: std::collections::HashMap<String, String>,
) {
    if m.is_empty() {
        app.db.del("tun_removed");
        app.db.del("tun_removed_tok");
        return;
    }
    tokens.retain(|k, _| m.contains_key(k));
    app.db.set(
        "tun_removed",
        &serde_json::to_string(m).unwrap_or_else(|_| "{}".into()),
    );
    app.db.set(
        "tun_removed_tok",
        &serde_json::to_string(&tokens).unwrap_or_else(|_| "{}".into()),
    );
}

pub(super) fn mark_removed(app: &App, id: &str, token: &str) {
    let _one = removed_edit();
    let mut m = removed_ids(app);
    m.insert(id.to_string(), now());
    // 3.69: its token is kept as long (sealed at rest), so the «gone» answer can be signed: an agent that knows the
    // panel signs uninstalls itself only on a signed one, never on one a man in the middle made up
    let mut t = removed_tokens(app);
    t.insert(id.to_string(), token.to_string());
    save_removed(app, &m, t);
}

/// The deleted servers whose time is over are forgotten for good. One the tunnel controller still has waits until that
/// is done (`tunnelapi::sweep`, as soon as the controller answers): its tunnels would stay there otherwise
pub(crate) fn drop_old_removed(app: &App) {
    let _one = removed_edit();
    let mut m = removed_ids(app);
    let before = m.len();
    m.retain(|id, at| now() - *at < REMOVED_SECS || crate::tunnelapi::may_have(app, id));
    gone_told()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|id, _| m.contains_key(id));
    if m.len() < before {
        save_removed(app, &m, removed_tokens(app));
    }
}

/// Server `id` hears that it is gone: its time begins again, so the removal is not cut off halfway (an uninstall that
/// failed asks again)
fn heard(app: &App, id: &str) {
    let _one = removed_edit();
    let mut m = removed_ids(app);
    if let Some(at) = m.get_mut(id) {
        *at = now();
        save_removed(app, &m, removed_tokens(app));
    }
}

/// A removal can be followed on the page for this long
const FOLLOW_SECS: i64 = 3600;

/// Removals nobody follows any more leave the memory (they hold the name of what was deleted)
pub(crate) fn drop_old_removals() {
    removals()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|_, x| now() - x.at < FOLLOW_SECS);
}

/// The token a removed server had (to sign the «gone» answer with)
pub(super) fn removed_token(app: &App, id: &str) -> Option<String> {
    removed_tokens(app).remove(id).filter(|x| !x.is_empty())
}

pub(crate) fn was_removed(app: &App, id: &str) -> bool {
    removed_ids(app).contains_key(id)
}

/// A removed server asked again: after `TOLD` answers its agent removes everything and uninstalls. What a report of it
/// that was still on its way put back into the memory goes too then
pub(super) fn note_gone(app: &App, server: &str) {
    let n = step_gone(server);
    if n == 1 || n == TOLD {
        heard(app, server);
    }
    if n == TOLD {
        crate::cleanup::forget_server(app, &crate::cleanup::Gone::agent(server));
    }
}

/// How often each removed server was told «gone» since the panel started. Not kept in the removal the page follows: a
/// panel that started again meanwhile follows none
fn gone_told() -> &'static Mutex<HashMap<String, u32>> {
    static G: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    G.get_or_init(Default::default)
}

/// Counts one «gone» answer to `server`: how many it had now. The one that is `TOLD` ends its removal
pub(super) fn step_gone(server: &str) -> u32 {
    let n = {
        let mut g = gone_told().lock().unwrap_or_else(|e| e.into_inner());
        let n = g.entry(server.to_string()).or_default();
        *n = n.saturating_add(1);
        *n
    };
    let mut r = removals().lock().unwrap_or_else(|e| e.into_inner());
    for s in r
        .values_mut()
        .flat_map(|x| x.steps.iter_mut())
        .filter(|s| s.server == server && s.what == "server")
    {
        s.ping = now();
        if n >= TOLD {
            s.state = "done".into();
        }
    }
    n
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
/// when the server answers again within `REMOVED_SECS`)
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
