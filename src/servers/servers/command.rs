//! The one command a server is installed with, and the tokens it proves itself with
use super::*;

/// The installer of this very version (the panel serves it, so a server that cannot reach GitHub
/// still gets it, and an agent can install the VPN part without downloading anything)
pub const INSTALL_SH: &str = include_str!("../../../install.sh");

/// how long a server's join token works (3.69: 15 minutes, single use; was 6 hours)
pub const JOIN_VALID: i64 = 15 * 60;

/// the token of a VPN install the panel asks the agent for itself: it never leaves the signed channel and the
/// install (packages from slow mirrors) runs before it is used
pub(super) const SETUP_JOIN_VALID: i64 = 45 * 60;

/// the agent version that can install the VPN part when the panel asks
pub(super) const SETUP_FROM: &str = "3.9.0";

/// The panel's own address for servers (agents and joining nodes): its domain and HTTPS port. Never
/// the separate subscription domain: that one only serves the subscription pages, so an agent given
/// it could never reach the panel.
pub fn panel_url(app: &App) -> String {
    let domain = app
        .env
        .get("DOMAIN")
        .map(|d| d.trim().to_string())
        .unwrap_or_default();
    if domain.is_empty() {
        return crate::api::origin(app);
    }
    match app
        .env
        .get("HTTPS_PORT")
        .map(|s| s.trim())
        .filter(|p| !p.is_empty() && *p != "443")
    {
        Some(p) => format!("https://{}:{}", domain, p),
        None => format!("https://{}", domain),
    }
}

pub(super) fn repo() -> String {
    let r = crate::admin::repo();
    if r.is_empty() {
        "kankiturk8770/kanki-panel".into()
    } else {
        r
    }
}

/// (pin, CA-valid, when read) of the panel's own certificate
pub(super) fn pin_cache() -> &'static std::sync::Mutex<Option<(String, bool, i64)>> {
    static C: std::sync::Mutex<Option<(String, bool, i64)>> = std::sync::Mutex::new(None);
    &C
}

/// 3.69: the public key pin of the panel's certificate as a new server sees it (`pin::probe` of `panel_url`), read
/// again every 10 minutes (a renewal), kept for the join commands. None when it cannot be read: the command then
/// has no pin and the server pins on first contact as before.
pub async fn panel_pin(app: &App) -> Option<(String, bool)> {
    if let Some((p, ca, at)) = pin_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    {
        if now() - at < 600 {
            return Some((p, ca));
        }
    }
    let url = reqwest::Url::parse(&panel_url(app)).ok()?;
    let host = url.host_str()?.to_string();
    let port = url.port_or_known_default()?;
    match crate::pin::probe(&host, port, None).await {
        Ok((p, ca)) => {
            *pin_cache().lock().unwrap_or_else(|e| e.into_inner()) = Some((p.clone(), ca, now()));
            Some((p, ca))
        }
        Err(e) => {
            eprintln!("join: the panel's own certificate could not be read at {}:{} ({}): commands carry no pin", host, port, e);
            None
        }
    }
}

/// `ca:sha256//…` / `self:sha256//…` for KANKI_PANEL_PIN (the last pin read; "" = none)
pub fn panel_pin_word() -> String {
    pin_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|(p, ca, _)| format!("{}:{}", if *ca { "ca" } else { "self" }, p))
        .unwrap_or_default()
}

/// The one command that makes a machine this server: everything installed, joined to the panel.
pub(super) fn command(app: &App, s: &TServer) -> String {
    let panel = panel_url(app);
    let repo = repo();
    let ports = s
        .ports
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let mut env = format!(
        "KANKI_REPO='{}' KANKI_PANEL='{}' KANKI_TUNNEL='{}:{}'",
        repo, panel, s.id, s.token
    );
    // 3.69: the panel's certificate key, so the new server trusts exactly this panel from its first contact
    let pin = panel_pin_word();
    if !pin.is_empty() {
        env.push_str(&format!(" KANKI_PANEL_PIN='{}'", pin));
    }
    if !s.join.is_empty() {
        env.push_str(&format!(" KANKI_JOIN='{}' KANKI_PORTS='{}'", s.join, ports));
    }
    if !s.domain.is_empty() {
        env.push_str(&format!(
            " KANKI_DOMAIN='{}' KANKI_SSL={}",
            s.domain,
            if s.no_ssl { 0 } else { 1 }
        ));
    }
    // the cores chosen when it was added (an installer from before ignores the extra argument)
    let cores = if s.cores.is_empty() || s.join.is_empty() {
        String::new()
    } else {
        format!(" --cores={}", s.cores.join(","))
    };
    // the installer from the panel first (works where GitHub is filtered), GitHub second
    format!(
        "curl -fsSL '{p}/dl/install.sh' -o /tmp/kanki-install.sh || curl -fsSL 'https://raw.githubusercontent.com/{r}/main/install.sh' -o /tmp/kanki-install.sh; {e} bash /tmp/kanki-install.sh{c}",
        p = panel,
        r = repo,
        e = env,
        c = cores
    )
}

/// The server whose one-time join token this is (its VPN part is joining)
pub fn join_server(app: &App, token: &str) -> Option<TServer> {
    if token.len() < 20 {
        return None;
    }
    tp::servers(app)
        .into_iter()
        .find(|s| !s.join.is_empty() && s.join_exp > now() && crate::util::ct_eq(&s.join, token))
}

/// Takes the join token of the server it belongs to out of the list (one registration at a time may use it):
/// the server, with the token as it was. `give_join_back` puts it back when that registration fails.
pub fn claim_join(app: &App, token: &str) -> Option<TServer> {
    if token.len() < 20 {
        return None;
    }
    let _edit = tp::servers_edit();
    let mut list = tp::servers(app);
    let s = list
        .iter_mut()
        .find(|s| !s.join.is_empty() && s.join_exp > now() && crate::util::ct_eq(&s.join, token))?;
    let taken = s.clone();
    s.join.clear();
    tp::save_servers(app, &list);
    Some(taken)
}

/// A claimed join token whose registration failed goes back to its server, unless the server got a new token
/// or a node meanwhile
pub fn give_join_back(app: &App, taken: &TServer) {
    let _edit = tp::servers_edit();
    let mut list = tp::servers(app);
    let Some(s) = list.iter_mut().find(|s| s.id == taken.id) else {
        return;
    };
    if s.join.is_empty() && s.join_exp == taken.join_exp && s.node == taken.node {
        s.join = taken.join.clone();
        tp::save_servers(app, &list);
    }
}

/// The server whose VPN part is node `nid`, when one is
pub fn node_owner(app: &App, nid: &str) -> Option<String> {
    tp::servers(app)
        .into_iter()
        .find(|s| s.node == nid)
        .map(|s| s.id)
}

/// The VPN part of server `sid` joined as node `nid`: linked, the token used up.
pub fn joined(app: &App, sid: &str, nid: &str) {
    let _edit = tp::servers_edit();
    let mut list = tp::servers(app);
    let Some(s) = list.iter_mut().find(|s| s.id == sid) else {
        return;
    };
    // a replaced machine came back as the same node: its cores, ports and users stay as they were
    if s.replace && s.node == nid {
        s.join.clear();
        s.replace = false;
        s.setup_at = 0;
        tp::save_servers(app, &list);
        eprintln!(
            "server {}: the new machine joined as the same node {}",
            sid, nid
        );
        return;
    }
    s.node = nid.to_string();
    s.join.clear();
    s.setup_at = 0;
    // off until switched on (Servers > the server's cores); the cores chosen when it was added are switched on now
    crate::cores::all_off(app, nid);
    let chosen = s.cores.clone();
    for c in chosen
        .iter()
        .filter(|c| matches!(c.as_str(), "wg" | "awg" | "hy2"))
    {
        if let Err(e) = crate::cores::set(app, nid, c, false) {
            eprintln!("server {}: {} not switched on: {}", sid, c, e);
        }
    }
    tp::save_servers(app, &list);
}

/// What the agent of server `s` is told about installing its VPN part: the request (until the agent
/// says it took it), or Null.
pub fn setup_for(app: &App, s: &TServer, reported: &Value) -> Value {
    if s.setup_at == 0 || s.join.is_empty() || s.join_exp <= now() || !s.node.is_empty() {
        return Value::Null;
    }
    if reported["req"].as_i64() == Some(s.setup_at) {
        return Value::Null;
    }
    json!({
        "req": s.setup_at,
        "panel": panel_url(app),
        "join": s.join,
        "ports": s.ports.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(","),
        "domain": s.domain,
        "repo": repo(),
        // only these are installed; one switched on later is installed then
        "cores": s.cores.join(","),
    })
}

/// The command of a server again (a new join token when the old one ran out)
pub(super) async fn command_again(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    guard!(app, h, "nodes");
    // 3.85: the command carries the server's agent token (its whole identity): a login, not an API token
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    panel_pin(&app).await;
    let edit = tp::servers_edit();
    let mut list = tp::servers(&app);
    let Some(s) = list.iter_mut().find(|s| s.id == id) else {
        return err(StatusCode::NOT_FOUND, "unknown server");
    };
    let relay = agent_only(s);
    if !relay && s.node.is_empty() && (s.join.is_empty() || s.join_exp <= now()) {
        s.join = rand_token(40);
        s.join_exp = now() + JOIN_VALID;
        if s.ports.len() != PROTOS.len() {
            s.ports = vec![];
        }
    }
    let need_ports = !relay && s.node.is_empty() && s.ports.is_empty();
    let s2 = s.clone();
    tp::save_servers(&app, &list);
    let s = if need_ports {
        let ports = allocate(&app);
        let mut list = tp::servers(&app);
        if let Some(x) = list.iter_mut().find(|x| x.id == id) {
            x.ports = ports;
        }
        tp::save_servers(&app, &list);
        list.into_iter().find(|x| x.id == id).unwrap_or(s2)
    } else {
        s2
    };
    drop(edit);
    // a server whose VPN part already joined only needs the agent part again
    let mut c = s.clone();
    if !s.node.is_empty() {
        c.join.clear();
    }
    Json(json!({ "ok": true, "command": command(&app, &c), "expires": s.join_exp })).into_response()
}
