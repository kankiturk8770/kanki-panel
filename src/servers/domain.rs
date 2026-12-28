//! A VPN server's domain changed from the panel, without losing the server. The panel first checks that the new
//! name points to this server, then asks the server (through its current, working address) to take a certificate
//! for it; only once the server has it does the panel move its API address, its endpoint, the server's domain and
//! its Xray address to the new name. A server that cannot get the certificate keeps everything as it was.
//!
//! On the server (`/agent/domain`): certificate (`certbot::ensure`), the TLS files Caddy and Hysteria read, the
//! renewal hook that copies them, `DOMAIN=` in kanki.env (the Hysteria SNI it reports), Caddy reloaded, Hysteria
//! restarted, then the agent restarts itself to read its new settings.
use crate::agents as tp;
use crate::api::err;
use crate::db::Node;
use crate::guard;
use crate::App;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::Arc;

type St = State<Arc<App>>;

/// How long the panel waits for the server: certbot may take its own limit (240 s) plus port 80 set aside
const CHANGE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

const ENV_FILE: &str = "/etc/kanki/kanki.env";
pub(crate) const TLS_DIR: &str = "/etc/kanki/tls";
/// The renewal hook install.sh writes (`get_cert`): it copies the renewed certificate to `TLS_DIR`
pub(crate) const TLS_HOOK: &str = "/etc/letsencrypt/renewal-hooks/deploy/kanki.sh";
/// The group that may read the TLS files (made by install.sh)
pub(crate) const TLS_GROUP: &str = "kankitls";
/// The services that read the TLS files (restarted on every renewal)
const TLS_UNITS: [&str; 2] = ["caddy.service", "hysteria-server.service"];

pub fn router() -> Router<Arc<App>> {
    Router::new().route("/api/servers/:id/domain", post(change))
}

/// "Node.Example.com." -> "node.example.com"; None when it is not a domain
pub fn clean(d: &str) -> Option<String> {
    let d = d.trim().trim_end_matches('.').to_ascii_lowercase();
    crate::certbot::valid_domain(&d).then_some(d)
}

/// (host, port) of an `https://host:port` API address
fn host_port(addr: &str) -> Option<(String, u16)> {
    let u = reqwest::Url::parse(addr).ok()?;
    if u.scheme() != "https" {
        return None;
    }
    Some((
        u.host_str()?.trim_matches(['[', ']']).to_ascii_lowercase(),
        u.port_or_known_default()?,
    ))
}

/// `ep` with its host replaced when it is `old` («old», «old:port»); any other endpoint stays
fn moved_endpoint(ep: &str, old: &str, new: &str) -> String {
    if crate::api::host_of_endpoint(ep) != old {
        return ep.to_string();
    }
    match ep.trim().rsplit_once(':') {
        Some((_, port)) if !ep.trim().starts_with('[') => format!("{}:{}", new, port),
        _ => new.to_string(),
    }
}

/// { domain }: the VPN part of server `id` (a server key: agent id or `node:<id>`) moves to a new domain
async fn change(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    let Some(domain) = b["domain"].as_str().and_then(clean) else {
        return err(
            StatusCode::BAD_REQUEST,
            "the domain is not valid (like node1.example.com, not an IP)",
        );
    };
    if id == "local" {
        return err(
            StatusCode::BAD_REQUEST,
            "the panel server's domain changes with Backup › Move to a new server",
        );
    }
    let (node, agent) = crate::servers::parts_of_key(&app, &id);
    let Some(n) = node.and_then(|n| app.db.node(&n)) else {
        return err(
            StatusCode::NOT_FOUND,
            "this server has no VPN part (its domain is used only by the VPN part)",
        );
    };
    if n.id == "local" {
        return err(
            StatusCode::BAD_REQUEST,
            "the panel server's domain changes with Backup › Move to a new server",
        );
    }
    let Some((old, port)) = host_port(&n.address) else {
        return err(
            StatusCode::BAD_REQUEST,
            "this server is reached over plain http (an old install): reinstall it to give it a domain",
        );
    };
    if old == domain {
        return err(
            StatusCode::BAD_REQUEST,
            "this is already the server's domain",
        );
    }
    let taken = app
        .db
        .nodes()
        .into_iter()
        .any(|x| x.id != n.id && host_port(&x.address).is_some_and(|(hh, _)| hh == domain));
    if taken {
        return err(
            StatusCode::CONFLICT,
            "another server already uses this domain",
        );
    }
    // one change of a server at a time (a second tap waits for nothing: it is refused)
    let Some(_busy) = Busy::take(&n.id) else {
        return err(
            StatusCode::CONFLICT,
            "this server's domain is being changed right now",
        );
    };
    if let Err(e) = points_here(&app, &n, agent.as_deref(), &domain, port).await {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    // the server takes the certificate first, over its current address; nothing in the panel changes before
    let r = crate::nodecall::remote_post_json_in(
        &app,
        &n,
        "/agent/domain",
        &json!({ "domain": domain }),
        CHANGE_TIMEOUT,
    )
    .await;
    match r {
        Some(v) if v["ok"].as_bool() == Some(true) => {}
        Some(v) if v["error"].is_string() => {
            return err(
                StatusCode::BAD_GATEWAY,
                &format!(
                    "nothing was changed: {}",
                    v["error"].as_str().unwrap_or_default()
                ),
            )
        }
        _ => {
            return err(
                StatusCode::BAD_GATEWAY,
                "nothing was changed: the server did not answer (if it runs an older version, press Update on it first)",
            )
        }
    }
    // the server answers only with its new certificate from now on: the panel must follow it
    let addr = match apply(&app, &n, agent.as_deref(), &old, &domain, port) {
        Ok(a) => a,
        Err(e) => {
            eprintln!(
                "server {}: moved to {} but not saved: {}",
                n.name, domain, e
            );
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("the server moved to {} but the panel could not save it ({}): set its API address to https://{}:{} by hand", domain, e, domain, port),
            );
        }
    };
    eprintln!("server {}: domain {} -> {}", n.name, old, domain);
    crate::events::acted(&app, agent.as_deref().unwrap_or(&id), "domain");
    crate::api::spawn_sync(&app);
    if let Some(a) = &agent {
        if let Err(e) = crate::tunnelapi::follow_address(&app, a, &old, &domain).await {
            return err(
                StatusCode::BAD_GATEWAY,
                &format!(
                    "the domain is changed, but a tunnel still uses the old one: {}",
                    e
                ),
            );
        }
    }
    Json(json!({ "ok": true, "address": addr })).into_response()
}

/// The new name resolves, and to this server when its address is known (the IPs of its current address and
/// endpoint, and the IP its agent reports from). Let's Encrypt checks it as well; this only gives the reason early.
async fn points_here(
    app: &App,
    n: &Node,
    agent: Option<&str>,
    domain: &str,
    port: u16,
) -> Result<(), String> {
    let private = app
        .env
        .get("ALLOW_PRIVATE_NODES")
        .is_some_and(|v| v.trim() == "1");
    let new: HashSet<IpAddr> = crate::util::public_host(domain, port, private)
        .await
        .map_err(|e| {
            format!(
                "{}: {} (point it to this server first: an A record, without a Cloudflare proxy)",
                domain, e
            )
        })?
        .into_iter()
        .map(|a| a.ip())
        .collect();
    let mut known: HashSet<IpAddr> = HashSet::new();
    let mut hosts = vec![
        host_port(&n.address).map(|x| x.0).unwrap_or_default(),
        crate::api::host_of_endpoint(&n.endpoint),
    ];
    if let Some(ip) = agent.and_then(tp::seen_ip) {
        hosts.push(crate::api::host_of_endpoint(&ip));
    }
    for h in hosts.into_iter().filter(|h| !h.is_empty()) {
        if let Ok(ip) = h.parse::<IpAddr>() {
            known.insert(ip);
        } else if let Ok(l) = crate::util::public_host(&h, port, private).await {
            known.extend(l.into_iter().map(|a| a.ip()));
        }
    }
    pointing(domain, &new, &known)
}

/// `domain` (resolving to `new`) is this server's when the server's IPs are unknown or one of them is in `new`
fn pointing(domain: &str, new: &HashSet<IpAddr>, known: &HashSet<IpAddr>) -> Result<(), String> {
    if known.is_empty() || !known.is_disjoint(new) {
        return Ok(());
    }
    let list = |s: &HashSet<IpAddr>| {
        let mut v: Vec<String> = s.iter().map(|i| i.to_string()).collect();
        v.sort();
        v.join(", ")
    };
    Err(format!(
        "{} points to {}, but this server is {}: change its DNS record first",
        domain,
        list(new),
        list(known)
    ))
}

/// The server has its certificate for `domain`: its API address, endpoint (when it was the old name), server
/// domain and Xray address follow. Returns the new API address.
fn apply(
    app: &App,
    n: &Node,
    agent: Option<&str>,
    old: &str,
    domain: &str,
    port: u16,
) -> Result<String, String> {
    let addr = format!("https://{}:{}", domain, port);
    let ep = moved_endpoint(&n.endpoint, old, domain);
    // a real certificate now: no self-signed pin is needed (and an old one would refuse it)
    app.db.exec(
        "UPDATE nodes SET address=?1, endpoint=?2, insecure=0 WHERE id=?3",
        &[&addr, &ep, &n.id],
    )?;
    app.forget_node_pins(&n.id, &n.address);
    app.forget_node_pins(&n.id, &addr);
    {
        let _edit = tp::servers_edit();
        let mut list = tp::servers(app);
        let mut changed = false;
        for s in list
            .iter_mut()
            .filter(|s| s.node == n.id || agent.is_some_and(|a| a == s.id))
        {
            s.domain = domain.to_string();
            if crate::api::host_of_endpoint(&s.addr) == old {
                s.addr = moved_endpoint(&s.addr, old, domain);
            }
            changed = true;
        }
        if changed {
            tp::save_servers(app, &list);
        }
    }
    if let Some(a) = agent {
        crate::xray::panel::rename_address(app, a, old, domain);
    }
    Ok(addr)
}

/// A domain change running for one node (dropped on every way out of the request)
struct Busy(String);

impl Busy {
    fn set() -> &'static std::sync::Mutex<HashSet<String>> {
        static S: std::sync::OnceLock<std::sync::Mutex<HashSet<String>>> =
            std::sync::OnceLock::new();
        S.get_or_init(Default::default)
    }
    fn take(id: &str) -> Option<Busy> {
        let mut s = Self::set().lock().unwrap_or_else(|e| e.into_inner());
        s.insert(id.to_string()).then(|| Busy(id.to_string()))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        Self::set()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

// ------------------------------------------------------------------ on the server

/// `/agent/domain` { domain }: this VPN server moves to `domain` (see the module). The agent restarts itself
/// right after a good answer, to read its new settings.
pub async fn agent_domain(Json(b): Json<Value>) -> Response {
    let Some(d) = b["domain"].as_str().and_then(clean) else {
        return Json(json!({ "ok": false, "error": "not a domain" })).into_response();
    };
    let r = tokio::task::spawn_blocking(move || on_server(&d))
        .await
        .unwrap_or_else(|e| Err(format!("the change stopped: {}", e)));
    match r {
        Ok(()) => {
            crate::admin::restart_self();
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => {
            eprintln!("domain: {}", e);
            Json(json!({ "ok": false, "error": e })).into_response()
        }
    }
}

/// The renewal hook for `domain` (the same script install.sh writes). The new files take the place of the old ones whole;
/// Caddy is told to read them, Hysteria2 sees them by itself (4.3: it was restarted, and everyone on it disconnected).
pub(crate) fn tls_hook(domain: &str) -> String {
    format!(
        "#!/bin/sh\nset -e\nfor f in privkey fullchain; do\n  cp -L /etc/letsencrypt/live/{d}/$f.pem {t}/$f.pem.new\n  chgrp {g} {t}/$f.pem.new; chmod 640 {t}/$f.pem.new\ndone\nfor f in privkey fullchain; do mv -f {t}/$f.pem.new {t}/$f.pem; done\nsystemctl reload caddy || true\n",
        d = domain,
        g = TLS_GROUP,
        t = TLS_DIR
    )
}

/// The domain a renewal hook copies the certificate of
fn hook_domain(hook: &str) -> Option<String> {
    let after = hook.split_once("/etc/letsencrypt/live/")?.1;
    clean(after.split_once('/')?.0)
}

/// The domains whose certificate this server's own web server and Hysteria2 show: the one the renewal hook copies and the
/// one of the settings. Err: not known (nothing may be deleted then). Blocking.
pub(crate) fn served() -> Result<Vec<String>, String> {
    let text = |p: &str| match std::fs::read_to_string(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        r => r.map_err(|e| format!("{}: {}", p, e)),
    };
    let mut v: Vec<String> = hook_domain(&text(TLS_HOOK)?)
        .into_iter()
        .chain(env_domain(&text(ENV_FILE)?))
        .collect();
    v.dedup();
    Ok(v)
}

/// This server's web server and Hysteria2 no longer show the certificate of `domain`: it is deleted when nothing else here
/// uses it. Blocking.
pub(crate) fn let_go(domain: &str) {
    for u in TLS_UNITS {
        crate::certbot::forget(domain, u);
    }
}

/// The hook of a server installed before 4.3 restarts Hysteria2 at every renewal: written anew. Blocking.
pub fn mend_hook() {
    crate::certbot::mend_deploy_hook();
    let Ok(old) = std::fs::read_to_string(TLS_HOOK) else {
        return;
    };
    let Some(new) = mended(&old) else {
        return;
    };
    let r = crate::util::write_private(TLS_HOOK, &new)
        .and_then(|_| crate::util::chmod_if_present(TLS_HOOK, 0o755));
    match r {
        Ok(()) => eprintln!("domain: a renewed certificate no longer restarts Hysteria2"),
        Err(e) => eprintln!("domain: {}: {}", TLS_HOOK, e),
    }
}

/// An old hook as it should be (None = it is, or it is not ours)
fn mended(hook: &str) -> Option<String> {
    let name = hook_domain(hook)?;
    hook.contains("restart hysteria-server")
        .then(|| tls_hook(&name))
}

/// `KEY=value` set in an env file's text (added when missing); every other line stays
fn env_with(text: &str, key: &str, value: &str) -> String {
    let p = format!("{}=", key);
    let mut hit = false;
    let mut out: Vec<String> = text
        .lines()
        .map(|l| {
            if !hit && l.starts_with(&p) {
                hit = true;
                format!("{}{}", p, value)
            } else {
                l.to_string()
            }
        })
        .collect();
    if !hit {
        out.push(format!("{}{}", p, value));
    }
    out.join("\n") + "\n"
}

/// A file Caddy (group kankitls) and Hysteria read: written whole, then 0640 with its group kept
fn write_shared(path: &str, data: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    crate::util::write_private_bytes(path, data).map_err(|e| format!("{}: {}", path, e))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o640))
        .map_err(|e| format!("{}: {}", path, e))
}

/// The domain in this server's settings
fn env_domain(env: &str) -> Option<String> {
    env.lines()
        .find_map(|l| l.strip_prefix("DOMAIN="))
        .and_then(clean)
}

fn on_server(domain: &str) -> Result<(), String> {
    let env = std::fs::read_to_string(ENV_FILE).map_err(|e| format!("{}: {}", ENV_FILE, e))?;
    if !env.lines().any(|l| l.trim() == "MODE=node") {
        return Err("only a VPN server's domain changes this way".into());
    }
    let old = env_domain(&env);
    // the certificate first: when Let's Encrypt refuses, nothing on this server has changed
    crate::certbot::ensure(domain, &TLS_UNITS)?;
    let (cert, key) = crate::certbot::files(domain);
    let cert = std::fs::read(&cert).map_err(|e| format!("{}: {}", cert, e))?;
    let key = std::fs::read(&key).map_err(|e| format!("{}: {}", key, e))?;
    write_shared(&format!("{}/privkey.pem", TLS_DIR), &key)?;
    write_shared(&format!("{}/fullchain.pem", TLS_DIR), &cert)?;
    {
        use std::os::unix::fs::PermissionsExt;
        if let Some(dir) = std::path::Path::new(TLS_HOOK).parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
        }
        crate::util::write_private(TLS_HOOK, &tls_hook(domain))
            .and_then(|_| {
                std::fs::set_permissions(TLS_HOOK, std::fs::Permissions::from_mode(0o755))
            })
            .map_err(|e| format!("{}: {}", TLS_HOOK, e))?;
    }
    // a real certificate now: clients check it (HY2_INSECURE empty)
    let env = env_with(&env_with(&env, "DOMAIN", domain), "HY2_INSECURE", "");
    crate::util::write_private(ENV_FILE, &env).map_err(|e| format!("{}: {}", ENV_FILE, e))?;
    let (ok, out) = crate::sys::run("systemctl", &["reload-or-restart", "caddy"], 60);
    if !ok {
        return Err(format!(
            "Caddy did not take the new certificate: {}",
            crate::sys::last_line(&out)
        ));
    }
    // the old name's certificate is no longer used by these services (deleted when nothing else uses it)
    if let Some(old) = old.filter(|o| o != domain) {
        let_go(&old);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn call(app: &Arc<App>, t: &str, key: &str, body: Value) -> (StatusCode, Value) {
        use tower::ServiceExt;
        let mut r = axum::http::Request::builder()
            .method("POST")
            .uri(format!("/api/servers/{}/domain", key))
            .header("content-type", "application/json")
            .header("x-forwarded-for", "203.0.113.73");
        if !t.is_empty() {
            r = r.header("authorization", format!("Bearer {}", t));
        }
        let res = crate::api::master_router(app.clone())
            .oneshot(r.body(axum::body::Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let st = res.status();
        let b = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        (st, serde_json::from_slice(&b).unwrap_or_default())
    }

    /// A node "n1" at swe.example.com (self-signed), its agent server "t1", an Xray entry at the old name, and a
    /// second node that must stay as it is
    fn setup() -> Arc<App> {
        let app = crate::test_app();
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,insecure) VALUES('n1','Sweden','https://swe.example.com:2096','swe.example.com:443','tok','custom',1)", &[]).unwrap();
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode) VALUES('n2','DE','https://de.example.com:2096','de.example.com','tok2','custom')", &[]).unwrap();
        let mut list = tp::servers(&app);
        list.push(tp::TServer {
            id: "t1".into(),
            name: "Sweden".into(),
            node: "n1".into(),
            domain: "swe.example.com".into(),
            addr: "swe.example.com".into(),
            ..Default::default()
        });
        tp::save_servers(&app, &list);
        let mut xs = crate::xray::panel::settings(&app);
        xs.servers.push(crate::xray::panel::XServer {
            server: "t1".into(),
            address: "swe.example.com".into(),
            ssl: true,
            ..Default::default()
        });
        app.db.set("xray_cfg", &serde_json::to_string(&xs).unwrap());
        app
    }

    #[tokio::test]
    async fn refusals_change_nothing() {
        let app = setup();
        let t = crate::auth::test_session(&app);
        let before = app.db.node("n1").unwrap();
        let ok = json!({ "domain": "se.example.com" });
        assert_eq!(
            call(&app, "", "t1", ok.clone()).await.0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            call(&app, "bad-token", "t1", ok.clone()).await.0,
            StatusCode::UNAUTHORIZED
        );
        for bad in [
            json!({}),
            json!({ "domain": "1.2.3.4" }),
            json!({ "domain": "-x.example.com" }),
            json!({ "domain": "a b.c" }),
        ] {
            assert_eq!(
                call(&app, &t, "t1", bad.clone()).await.0,
                StatusCode::BAD_REQUEST,
                "{}",
                bad
            );
        }
        assert_eq!(
            call(&app, &t, "local", ok.clone()).await.0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            call(&app, &t, "nope", ok.clone()).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            call(&app, &t, "t1", json!({ "domain": "swe.example.com" }))
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
        // another server's domain
        assert_eq!(
            call(&app, &t, "t1", json!({ "domain": "de.example.com" }))
                .await
                .0,
            StatusCode::CONFLICT
        );
        // a name that never resolves (RFC 6761): refused before the server is asked
        let (st, v) = call(
            &app,
            &t,
            "node:n1",
            json!({ "domain": "se.example.invalid" }),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{}", v);
        // a change already running for this server: the second tap is refused
        let busy = Busy::take("n1").unwrap();
        assert_eq!(
            call(&app, &t, "t1", ok.clone()).await.0,
            StatusCode::CONFLICT
        );
        drop(busy);
        assert!(Busy::take("n1").is_some());
        let after = app.db.node("n1").unwrap();
        assert_eq!(
            (after.address, after.endpoint, after.insecure),
            (before.address, before.endpoint, before.insecure)
        );
        assert_eq!(tp::servers(&app)[0].domain, "swe.example.com");
    }

    #[test]
    fn the_panel_follows_the_server_to_its_new_name() {
        let app = setup();
        let n = app.db.node("n1").unwrap();
        let addr = apply(
            &app,
            &n,
            Some("t1"),
            "swe.example.com",
            "se.example.com",
            2096,
        )
        .unwrap();
        assert_eq!(addr, "https://se.example.com:2096");
        let n = app.db.node("n1").unwrap();
        assert_eq!(
            (n.address.as_str(), n.endpoint.as_str(), n.insecure),
            ("https://se.example.com:2096", "se.example.com:443", false)
        );
        let s = tp::servers(&app)
            .into_iter()
            .find(|s| s.id == "t1")
            .unwrap();
        assert_eq!(
            (s.domain.as_str(), s.addr.as_str()),
            ("se.example.com", "se.example.com")
        );
        let xs = crate::xray::panel::settings(&app);
        assert_eq!(
            xs.servers
                .iter()
                .find(|x| x.server == "t1")
                .unwrap()
                .address,
            "se.example.com"
        );
        // the other server is untouched
        let d = app.db.node("n2").unwrap();
        assert_eq!(
            (d.address.as_str(), d.endpoint.as_str()),
            ("https://de.example.com:2096", "de.example.com")
        );
    }

    #[test]
    fn the_new_name_must_point_to_the_server() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let new: HashSet<IpAddr> = [ip("5.5.5.5")].into();
        assert!(pointing(
            "se.example.com",
            &new,
            &[ip("5.5.5.5"), ip("6.6.6.6")].into()
        )
        .is_ok());
        assert!(pointing("se.example.com", &new, &HashSet::new()).is_ok());
        let e = pointing("se.example.com", &new, &[ip("7.7.7.7")].into()).unwrap_err();
        assert!(e.contains("5.5.5.5") && e.contains("7.7.7.7"), "{}", e);
    }

    #[test]
    fn names_and_endpoints() {
        assert_eq!(
            clean(" SE.Example.com. ").as_deref(),
            Some("se.example.com")
        );
        for bad in [
            "1.2.3.4",
            "-x.example.com",
            "a b.example.com",
            "x",
            "a;b.example.com",
        ] {
            assert!(clean(bad).is_none(), "{}", bad);
        }
        assert_eq!(
            host_port("https://swe.example.com:2096"),
            Some(("swe.example.com".into(), 2096))
        );
        assert!(host_port("http://swe.example.com:2096").is_none());
        assert_eq!(
            moved_endpoint("swe.example.com", "swe.example.com", "se.example.com"),
            "se.example.com"
        );
        assert_eq!(
            moved_endpoint("swe.example.com:443", "swe.example.com", "se.example.com"),
            "se.example.com:443"
        );
        assert_eq!(
            moved_endpoint("5.5.5.5", "swe.example.com", "se.example.com"),
            "5.5.5.5"
        );
        let e = env_with(
            "MODE=node\nDOMAIN=swe.example.com\nHY2_INSECURE=1\n",
            "DOMAIN",
            "se.example.com",
        );
        assert_eq!(
            env_with(&e, "HY2_INSECURE", ""),
            "MODE=node\nDOMAIN=se.example.com\nHY2_INSECURE=\n"
        );
        assert_eq!(
            env_with("MODE=node\n", "DOMAIN", "a.example.com"),
            "MODE=node\nDOMAIN=a.example.com\n"
        );
    }

    /// The real script with the paths of a test folder: the pair changes whole, and nothing is restarted
    #[test]
    fn the_domain_a_server_shows_is_read_from_its_hook_and_settings() {
        assert_eq!(
            hook_domain(&tls_hook("node.example.com")).as_deref(),
            Some("node.example.com")
        );
        assert_eq!(hook_domain("#!/bin/sh\nexit 0\n"), None);
        assert_eq!(
            env_domain("MODE=node\nDOMAIN=Node.Example.com\nHY2_PORT=8443\n").as_deref(),
            Some("node.example.com")
        );
        // a server with an address only has no certificate of a domain
        for env in ["MODE=node\nDOMAIN=\n", "MODE=node\nDOMAIN=9.9.9.9\n", ""] {
            assert_eq!(env_domain(env), None, "{:?}", env);
        }
    }

    #[test]
    fn a_renewed_certificate_takes_the_place_of_the_old_one_and_restarts_nobody() {
        let d = std::env::temp_dir().join(format!("kanki-hook-{}", crate::util::rand_token(8)));
        let (live, tls, bin) = (d.join("live"), d.join("tls"), d.join("bin"));
        for x in [&live, &tls, &bin] {
            std::fs::create_dir_all(x).unwrap();
        }
        let said = d.join("said");
        let tool = |name: &str, body: String| {
            let f = bin.join(name);
            std::fs::write(&f, format!("#!/bin/sh\n{}\n", body)).unwrap();
            let f = f.to_str().unwrap().to_string();
            crate::util::chmod_if_present(&f, 0o755).unwrap();
        };
        tool("systemctl", format!("echo \"$@\" >> {}", said.display()));
        tool("chgrp", "exit 0".into());
        for f in ["fullchain", "privkey"] {
            std::fs::write(live.join(format!("{}.pem", f)), format!("new {}", f)).unwrap();
            std::fs::write(tls.join(format!("{}.pem", f)), "old").unwrap();
        }
        let script = tls_hook("se.example.com")
            .replace(
                "/etc/letsencrypt/live/se.example.com",
                live.to_str().unwrap(),
            )
            .replace(TLS_DIR, tls.to_str().unwrap());
        let path = format!("{}:/usr/bin:/bin", bin.display());
        let run = || {
            std::process::Command::new("/bin/sh")
                .args(["-c", &script])
                .env("PATH", &path)
                .status()
                .unwrap()
                .success()
        };
        assert!(run());
        let has = |f: &str| std::fs::read_to_string(tls.join(f)).unwrap();
        assert_eq!(has("fullchain.pem"), "new fullchain");
        assert_eq!(has("privkey.pem"), "new privkey");
        assert_eq!(std::fs::read_to_string(&said).unwrap(), "reload caddy\n");
        // half a pair never takes the place of a whole one
        std::fs::write(live.join("privkey.pem"), "newer").unwrap();
        std::fs::remove_file(live.join("fullchain.pem")).unwrap();
        assert!(!run());
        assert_eq!(has("privkey.pem"), "new privkey");
        std::fs::remove_dir_all(&d).unwrap();
        // a hook from before 4.3 is written anew for the same name, any other is left alone
        let old = "#!/bin/sh\ncp -L /etc/letsencrypt/live/se.example.com/fullchain.pem /etc/kanki/tls/fullchain.pem\nsystemctl restart hysteria-server 2>/dev/null || true\n";
        assert_eq!(mended(old), Some(tls_hook("se.example.com")));
        assert_eq!(mended(&tls_hook("se.example.com")), None);
        assert_eq!(
            mended("#!/bin/sh\nsystemctl restart hysteria-server\n"),
            None
        );
    }
}
