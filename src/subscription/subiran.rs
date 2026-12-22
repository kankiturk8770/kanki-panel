//! Subscription link on an Iran server.
//!
//! Some Iranian ISPs block the panel's domain, so the subscription is also served from a tunnel server
//! inside Iran: https://<domain>:<port>/sub/<code>. The panel keeps one tunnel on the kanki-tunnel
//! controller from that server (entry) to the panel server (exit) that carries two loopback ports there
//! to the panel's web and TLS listeners (`reconcile_tunnel`). The agent there gets SSL for the domain with certbot and runs an HTTPS listener that
//! sends each request through the tunnel. Like the separate subscription domain, only the
//! subscription pages, the config downloads and the assets pass; the admin panel does not.
use crate::api::err;
use crate::guard;
use crate::util::{rand_token, sha256_hex};
use crate::App;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

type St = State<Arc<App>>;

/// name of the relay's tunnel on the controller
const TUNNEL_NAME: &str = "subiran";
/// local port on the Iran server that reaches the panel's web listener
const LOCAL_PORT: u16 = 10855;
const DEFAULT_PORT: u16 = 2053;
/// the hidden tunnel's port on the Iran server (the next free one is taken)
const TUNNEL_PORT: u16 = 8447;
/// paths that are served (the same as on the separate subscription domain)
/// 3.77.1: the Kanki app's own API (catalog, trial, TON orders, toman handover) and its return link too
/// 3.80: the one-tap client downloads (`clientdl`): their four exact paths (`subdomain::PUBLIC_DL`), never the
/// agents' /dl/ files
const PUBLIC: &[&str] = &["/sub/", "/api/config/", "/assets/", "/tg/", "/api/app/"];
/// Under the public prefixes but never public: the bot admins' mini app API and the panel's own script
const PRIVATE: &[&str] = &["/tg/api/admin/", "/assets/panel/"];
/// The only paths a POST may go to: the app API and the mini app's own (not its admins') API
const POST_TO: &[&str] = &["/api/app/", "/tg/api/"];
/// The largest request body the relay passes on (only the app API's POSTs have one; the panel takes 4 KB there)
pub const APP_BODY_MAX: usize = 4096;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct SubIran {
    /// the tunnel server inside Iran (empty = off)
    pub server: String,
    pub domain: String,
    pub port: u16,
    /// the hidden tunnel's listening port on that server
    pub tunnel_port: u16,
    /// the id the kanki-tunnel controller gave the hidden tunnel ("" = none made yet)
    pub tunnel_id: String,
    pub token: String,
    /// the server served HTTPS once: subscription links use it from then on
    pub ready: bool,
}

/// What the agent of the Iran server runs.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct SubCfg {
    pub domain: String,
    pub port: u16,
    /// where the panel is reached on that server ("127.0.0.1:<port>", through the tunnel)
    pub upstream: String,
    /// 3.69: the key the relay signs each request's client address with (`relay_header`); "" = a panel from
    /// before (nothing is signed, the panel sees the relay's own address as before)
    pub relay_key: String,
    /// 3.72: relay Let's Encrypt's port 80 (only `/.well-known/acme-challenge/`) to the panel; false from a panel before
    pub acme: bool,
    /// 3.72: "" = terminate TLS here (as before); else where the encrypted connections go untouched (the hidden
    /// tunnel's port to the panel's TLS listener): passthrough, this server holds no certificate and sees no request
    pub passthrough: String,
}

/// The header a trusted Iran relay adds: `v1;<ts>;<nonce>;<hex HMAC>` over the client address and the request line
pub const RELAY_HEADER: &str = "x-kanki-relay";
/// How old a relayed request may be (the relay and the panel both keep their clocks with NTP)
const RELAY_SKEW: i64 = 120;

/// The relay key of the subscription relay: HMAC of its own secret (the hidden tunnel's token), never stored apart
pub fn relay_key(s: &SubIran) -> String {
    use hmac::{Hmac, Mac};
    if s.token.is_empty() {
        return String::new();
    }
    let Ok(mut m) = Hmac::<sha2::Sha256>::new_from_slice(s.token.as_bytes()) else {
        return String::new();
    };
    m.update(b"kanki-relay-key-v1");
    hex::encode(m.finalize().into_bytes())
}

fn relay_mac(
    key: &str,
    ts: i64,
    nonce: &str,
    client: &str,
    method: &str,
    target: &str,
) -> Option<hmac::Hmac<sha2::Sha256>> {
    use hmac::Mac;
    let mut m = hmac::Hmac::<sha2::Sha256>::new_from_slice(key.as_bytes()).ok()?;
    m.update(
        format!(
            "kanki-relay-v1\n{}\n{}\n{}\n{}\n{}",
            ts, nonce, client, method, target
        )
        .as_bytes(),
    );
    Some(m)
}

/// The value of `RELAY_HEADER` for one request
pub fn relay_header(key: &str, client: &str, method: &str, target: &str, ts: i64) -> String {
    use hmac::Mac;
    let nonce = hex::encode(rand::random::<[u8; 16]>());
    let sig = relay_mac(key, ts, &nonce, client, method, target)
        .map(|m| hex::encode(m.finalize().into_bytes()))
        .unwrap_or_default();
    format!("v1;{};{};{}", ts, nonce, sig)
}

/// The panel's side: the client address a relayed request carries, when its header was made with this panel's relay
/// key for exactly this request (method, path) and this address, recently and only once
pub fn verified_client(
    app: &App,
    h: &axum::http::HeaderMap,
    method: &str,
    target: &str,
    now: i64,
) -> Option<String> {
    use hmac::Mac;
    let v = h.get(RELAY_HEADER)?.to_str().ok()?;
    let key = relay_key(&settings(app));
    if key.is_empty() {
        return None;
    }
    let mut it = v.split(';');
    let (ver, ts, nonce, sig) = (it.next()?, it.next()?, it.next()?, it.next()?);
    if ver != "v1"
        || it.next().is_some()
        || nonce.len() != 32
        || !nonce.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    let ts: i64 = ts.parse().ok()?;
    if now.abs_diff(ts) > RELAY_SKEW as u64 || ts < crate::sign::floor() {
        return None;
    }
    // the address the relay named (the rightmost one: the relay adds exactly one)
    let client = h
        .get("x-forwarded-for")?
        .to_str()
        .ok()?
        .split(',')
        .next_back()?
        .trim()
        .to_string();
    client.parse::<std::net::IpAddr>().ok()?;
    let sig = hex::decode(sig).ok()?;
    relay_mac(&key, ts, nonce, &client, method, target)?
        .verify_slice(&sig)
        .ok()?;
    crate::sign::remember_relay(&nonce.to_ascii_lowercase(), ts, now).then_some(client)
}

pub fn settings(app: &App) -> SubIran {
    serde_json::from_str(&app.db.get("sub_iran")).unwrap_or_default()
}

fn save(app: &App, s: &SubIran) {
    app.db
        .set("sub_iran", &serde_json::to_string(s).unwrap_or_default());
}

/// The server was removed from the panel: the subscription is no longer served from it.
pub(crate) fn forget_server(app: &App, id: &str) {
    let _g = edit().lock().unwrap_or_else(|e| e.into_inner());
    let s = settings(app);
    if s.server == id {
        save(
            app,
            &SubIran {
                token: s.token,
                tunnel_port: s.tunnel_port,
                tunnel_id: s.tunnel_id,
                ..Default::default()
            },
        );
    }
}

fn on(s: &SubIran) -> bool {
    !s.server.is_empty() && !s.domain.is_empty() && s.port > 0
}

/// https://domain, with the port unless it is 443
pub fn link_base(domain: &str, port: u16) -> String {
    if port == 443 || port == 0 {
        format!("https://{}", domain)
    } else {
        format!("https://{}:{}", domain, port)
    }
}

/// Base of the subscription links when the Iran server serves them (None = not set up or not ready yet).
pub fn origin(app: &App) -> Option<String> {
    let s = settings(app);
    (on(&s) && s.ready).then(|| link_base(&s.domain, s.port))
}

/// Where the panel's web listener is, from the panel server itself.
fn panel_target(app: &App) -> (String, u16) {
    // an IPv6 address bare ("::1", not "[::1]"): it is bound as it is and put in brackets by `host_port`
    let bind = app
        .env
        .get("PANEL_BIND")
        .map(|s| {
            s.trim()
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_string()
        })
        .unwrap_or_default();
    let host = if bind.is_empty() || bind == "0.0.0.0" || bind == "::" || bind == "[::]" {
        "127.0.0.1".to_string()
    } else {
        bind
    };
    let port = app
        .env
        .get("PANEL_PORT")
        .and_then(|p| p.trim().parse().ok())
        .unwrap_or(8080);
    (host, port)
}

/// Where the panel dials the hidden tunnel: the subscription domain itself. Its A record must point to the Iran
/// server for the SSL certificate, while the address set on the server for other tunnels may be another name
/// (a CDN, an old domain) the panel cannot reach the tunnel port on.
fn dial(s: &SubIran) -> String {
    format!("{}:{}", s.domain.trim(), s.tunnel_port)
}

/// The hidden tunnel the controller should hold (None = the relay is off): the Iran server (entry) listens on
/// `tunnel_port`, the panel dials it by the subscription domain, and the two forwarded ports listen on the Iran
/// server's loopback only (its HTTPS listener is the only way in)
fn want(s: &SubIran, host: &str, port: u16) -> Option<Value> {
    if !on(s) || s.tunnel_port == 0 {
        return None;
    }
    Some(json!({
        "name": TUNNEL_NAME,
        "entry": crate::tunnelapi::agent_id(&s.server),
        "exit": crate::tunnelapi::PANEL_AGENT,
        "kind": "link",
        "mode": "reverse",
        "transport": "tcp",
        "port": s.tunnel_port,
        "conns": 4,
        "tcp": [format!("{}:{}", LOCAL_PORT, port), format!("{}:{}", LOCAL_TLS_PORT, PANEL_TLS_PORT)],
        "target": host,
        "dial": s.domain.trim(),
        "bind": "127.0.0.1",
        "enabled": true,
    }))
}

/// The controller's tunnel `t` is the one `w` asks for (its ends are panel server ids)
fn same(t: &crate::tunnelapi::Tunnel, w: &Value) -> bool {
    let tcp: Vec<String> = w["tcp"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let st = |k: &str| w[k].as_str().unwrap_or("").to_string();
    t.entry == crate::tunnelapi::server_id(&st("entry"))
        && t.exit == crate::tunnelapi::server_id(&st("exit"))
        && t.name == st("name")
        && t.kind == st("kind")
        && t.mode == st("mode")
        && t.transport == st("transport")
        && u64::from(t.port) == w["port"].as_u64().unwrap_or(0)
        && u64::from(t.conns) == w["conns"].as_u64().unwrap_or(0)
        && t.tcp == tcp
        && t.udp.is_empty()
        && t.target == st("target")
        && t.dial == st("dial")
        && t.bind == st("bind")
        && t.enabled
}

/// Stores the controller's id of the hidden tunnel, unless the admin changed the relay meanwhile
fn keep_id(app: &App, was: &SubIran, id: &str) {
    let _g = edit().lock().unwrap_or_else(|e| e.into_inner());
    let mut s = settings(app);
    if s.server == was.server && s.tunnel_port == was.tunnel_port && s.domain == was.domain {
        s.tunnel_id = id.to_string();
        save(app, &s);
    }
}

/// Makes the controller hold the hidden tunnel the settings ask for: added, changed or deleted. Called after each
/// refresh of the controller's state; nothing is sent while the copy already matches.
pub async fn reconcile_tunnel(app: &App) -> Result<bool, String> {
    let s = settings(app);
    let (host, port) = panel_target(app);
    let w = want(&s, &host, port);
    let snap = crate::tunnelapi::snapshot();
    if snap.at == 0 {
        return Ok(false);
    }
    let cur = (!s.tunnel_id.is_empty())
        .then(|| snap.tunnels.iter().find(|t| t.id == s.tunnel_id))
        .flatten();
    let Some(c) = crate::tunnelapi::client::Client::of(app)? else {
        return Ok(false);
    };
    match (w, cur) {
        (None, None) => {
            if !s.tunnel_id.is_empty() {
                keep_id(app, &s, "");
            }
            Ok(false)
        }
        (None, Some(t)) => {
            let (code, v) = c
                .call(
                    reqwest::Method::DELETE,
                    &format!("/v1/tunnels/{}", t.id),
                    None,
                )
                .await?;
            if code != 200 && code != 404 {
                return Err(crate::tunnelapi::client::error_of(code, &v));
            }
            eprintln!("subiran: the hidden tunnel {} is deleted", t.id);
            keep_id(app, &s, "");
            Ok(true)
        }
        (Some(w), Some(t)) if same(t, &w) => Ok(false),
        (Some(w), Some(t)) => {
            let (code, v) = c
                .call(
                    reqwest::Method::PUT,
                    &format!("/v1/tunnels/{}", t.id),
                    Some(&w),
                )
                .await?;
            if code != 200 {
                return Err(crate::tunnelapi::client::error_of(code, &v));
            }
            eprintln!("subiran: the hidden tunnel {} is changed", t.id);
            Ok(true)
        }
        (Some(w), None) => {
            let (code, v) = c
                .call(reqwest::Method::POST, "/v1/tunnels", Some(&w))
                .await?;
            let id = v["id"].as_str().unwrap_or("");
            if code != 201 || id.is_empty() {
                return Err(crate::tunnelapi::client::error_of(code, &v));
            }
            eprintln!("subiran: the hidden tunnel {} is added", id);
            keep_id(app, &s, id);
            Ok(true)
        }
    }
}

/// The listener config for the agent of server `sid` (Null = none there).
pub fn cfg_for(app: &App, sid: &str) -> Value {
    let s = settings(app);
    if !on(&s) || s.server != sid {
        return Value::Null;
    }
    let m = mode(&s);
    json!(SubCfg {
        domain: s.domain.clone(),
        port: s.port,
        upstream: format!("127.0.0.1:{}", LOCAL_PORT),
        relay_key: relay_key(&s),
        acme: m != "terminate",
        passthrough: if m == "passthrough" {
            format!("127.0.0.1:{}", LOCAL_TLS_PORT)
        } else {
            String::new()
        },
    })
}

fn last_status() -> &'static Mutex<HashMap<String, Value>> {
    static S: OnceLock<Mutex<HashMap<String, Value>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// What the agent of server `sid` reported about the listener.
pub fn ingest(app: &Arc<App>, sid: &str, st: &Value) {
    let s = settings(app);
    // 3.72: in passthrough the certificate is the panel's own: its end date is what the warning watches
    let mut st = st.clone();
    if st["mode"].as_str() == Some("passthrough") {
        if let (Some(o), serde_json::Value::Object(h)) =
            (st.as_object_mut(), crate::certbot::health(&s.domain))
        {
            o.extend(h);
        }
    }
    let st = &st;
    last_status()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(sid.to_string(), st.clone());
    if on(&s) && s.server == sid {
        if let Some(text) = cert_warning(st, crate::util::now(), &app.db.get("subiran_cert_warned"))
        {
            app.db
                .set("subiran_cert_warned", &crate::util::now().to_string());
            tokio::spawn(async move { crate::monitor::notify(&text, None).await });
        }
    }
    let served = |s: &SubIran| {
        on(s)
            && !s.ready
            && s.server == sid
            && st["active"].as_bool() == Some(true)
            && st["domain"].as_str() == Some(s.domain.as_str())
            && st["port"].as_u64() == Some(s.port as u64)
    };
    if served(&s) {
        // again under the lock: the admin may have changed the link since it was read above
        let _g = edit().lock().unwrap_or_else(|e| e.into_inner());
        let s = settings(app);
        if served(&s) {
            save(app, &SubIran { ready: true, ..s });
        }
    }
}

/// A Telegram note for the admin when the certificate of the Iran subscription link is about to end or
/// has ended (the apps cannot read the subscription with an expired one); at most every 12 hours.
fn cert_warning(st: &Value, now: i64, last: &str) -> Option<String> {
    let end = st["cert_end"].as_i64().filter(|e| *e > 0)?;
    let days = (end - now).div_euclid(86400);
    if days >= 7 || now - last.parse::<i64>().unwrap_or(0) < 12 * 3600 {
        return None;
    }
    let domain = st["domain"].as_str().unwrap_or("");
    let why = st["renew_error"].as_str().unwrap_or("");
    let head = if end <= now {
        format!("⚠️ گواهی SSL لینک اشتراک ایران ({}) منقضی شده: اپ‌ها نمی‌توانند اشتراک را از آن بخوانند.", domain)
    } else {
        format!(
            "⚠️ گواهی SSL لینک اشتراک ایران ({}) {} روز دیگر تمام می‌شود و هنوز تمدید نشده.",
            domain, days
        )
    };
    Some(format!(
        "{}\n{}Let's Encrypt باید از بیرون ایران به پورت 80 آن سرور برسد. بعد از رفع مشکل: پنل › تنظیمات › لینک اشتراک ایران › «دوباره گرفتن SSL».",
        head,
        if why.is_empty() { String::new() } else { format!("علت: {}\n", why) }
    ))
}

#[cfg(test)]
mod cert_tests {
    use serde_json::json;

    #[test]
    fn the_admin_hears_about_an_ending_certificate_twice_a_day_at_most() {
        let now = 1_800_000_000;
        let st = |days: i64| json!({ "domain": "s.example.com", "cert_end": now + days * 86400 + 60, "renew_error": "port 80 closed" });
        assert!(super::cert_warning(&st(30), now, "").is_none());
        let t = super::cert_warning(&st(3), now, "").unwrap();
        assert!(t.contains("3 روز") && t.contains("port 80 closed"));
        assert!(super::cert_warning(&st(-1), now, "")
            .unwrap()
            .contains("منقضی"));
        // told an hour ago: not again yet
        assert!(super::cert_warning(&st(-1), now, &(now - 3600).to_string()).is_none());
        assert!(super::cert_warning(&json!({ "cert_end": 0 }), now, "").is_none());
    }
}

/// TCP ports already used on server `sid`: port 80 (the SSL check), this link's own local ports, every other
/// tunnel's TCP ports there (the controller's `needs`) and the enabled Xray inbounds there.
fn taken_ports(app: &App, sid: &str) -> Vec<u16> {
    let own = settings(app).tunnel_id;
    let mut v = vec![80, LOCAL_PORT, LOCAL_TLS_PORT];
    for t in crate::tunnelapi::tunnels()
        .iter()
        .filter(|t| t.enabled && t.id != own)
    {
        v.extend(
            t.needs
                .iter()
                .filter(|(s, _, udp)| s == sid && !udp)
                .map(|(_, p, _)| *p),
        );
    }
    v.extend(
        crate::xray::panel::settings(app)
            .inbounds
            .iter()
            .filter(|i| i.enabled && i.server == sid)
            .map(|i| i.port),
    );
    v.retain(|p| *p > 0);
    v.sort_unstable();
    v.dedup();
    v
}

/// Held across every read-change-write of `sub_iran` (the admin's change, a server removed, the listener
/// reported ready): none of them writes back a copy another one changed meanwhile
fn edit() -> &'static Mutex<()> {
    static L: Mutex<()> = Mutex::new(());
    &L
}

// ------------------------------------------------------------------ admin API

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/api/sub-iran", get(get_cfg).put(put_cfg))
        .route("/.well-known/acme-challenge/:token", get(acme_challenge))
}

async fn get_cfg(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    let s = settings(&app);
    let names = crate::agents::server_names(&app);
    let locs = crate::agents::server_locs(&app);
    let mut agents: Vec<Value> = names
        .iter()
        .map(|(k, v)| json!({ "id": k, "name": v, "ip": crate::agents::seen_ip(k).unwrap_or_default(), "loc": locs.get(k).map(|x| x.0.clone()).unwrap_or_default() }))
        .collect();
    agents.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let status = last_status()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&s.server)
        .cloned()
        .unwrap_or(Value::Null);
    let snap = crate::tunnelapi::snapshot();
    let route = snap
        .routes
        .iter()
        .find(|r| !s.tunnel_id.is_empty() && r.id == s.tunnel_id);
    let tunnel = match (on(&s), route) {
        (false, _) => "",
        (true, Some(r)) if r.up => "up",
        (true, Some(_)) => "down",
        // not on the controller yet: no controller set, or the Iran server or the panel is not its agent
        (true, None) => "missing",
    };
    // each end's kanki-tunnel agent on the controller: null = not enrolled there yet
    let now = crate::util::now();
    let agent = |id: &str| {
        snap.agents
            .iter()
            .find(|a| a.id == id)
            .map(|a| json!({ "enrolled": a.enrolled, "online": a.online(now) }))
    };
    let detail = if tunnel == "down" || tunnel == "missing" {
        json!({
            "port": s.tunnel_port,
            "dial": dial(&s),
            "iran": route.map(|r| r.entry_status.clone()).unwrap_or(Value::Null),
            "panel": route.map(|r| r.exit_status.clone()).unwrap_or(Value::Null),
            "iran_agent": agent(&crate::tunnelapi::agent_id(&s.server)),
            "panel_agent": agent(crate::tunnelapi::PANEL_AGENT),
            "configured": crate::tunnelapi::client::settings(&app).is_set(),
            "controller": snap.error,
        })
    } else {
        Value::Null
    };
    Json(json!({
        "server": s.server, "domain": s.domain, "port": if s.port == 0 { DEFAULT_PORT } else { s.port }, "ready": s.ready,
        "link": if on(&s) { link_base(&s.domain, s.port) } else { String::new() },
        "agents": agents, "status": status, "tunnel": tunnel, "tunnel_detail": detail,
        // 3.72: "passthrough" (zero-knowledge), "acme" (the panel is taking its certificate) or "terminate" (HMAC)
        "mode": mode(&s),
    }))
    .into_response()
}

async fn put_cfg(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "settings");
    let _g = edit().lock().unwrap_or_else(|e| e.into_inner());
    let mut s = settings(&app);
    let server = b["server"].as_str().unwrap_or("").trim().to_string();
    let raw = b["domain"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let domain = raw
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();
    // empty = off
    if server.is_empty() || domain.is_empty() {
        save(
            &app,
            &SubIran {
                token: s.token,
                tunnel_port: s.tunnel_port,
                tunnel_id: s.tunnel_id,
                ..Default::default()
            },
        );
        crate::tunnelapi::wake();
        return Json(json!({ "ok": true })).into_response();
    }
    if !crate::agents::server_names(&app).contains_key(&server) {
        return err(
            StatusCode::BAD_REQUEST,
            "pick a tunnel server (add it first in Servers with its one-line install command)",
        );
    }
    if domain.len() > 253 || !crate::certbot::valid_domain(&domain) {
        return err(StatusCode::BAD_REQUEST, "Write a domain like sub.example.com (English letters; use the punycode form for a Persian domain)");
    }
    let port = b["port"]
        .as_u64()
        .or_else(|| b["port"].as_str().and_then(|p| p.trim().parse().ok()))
        .unwrap_or(DEFAULT_PORT as u64);
    if !(1..=65535).contains(&port) {
        return err(
            StatusCode::BAD_REQUEST,
            "the port is a number from 1 to 65535",
        );
    }
    let port = port as u16;
    let taken = taken_ports(&app, &server);
    if taken.contains(&port) || port == LOCAL_PORT {
        return err(StatusCode::BAD_REQUEST, &format!("port {} is already used on that server (another tunnel or the SSL check on port 80); pick another one", port));
    }
    // the hidden tunnel to the panel already listens on that server's port (it stays while the server stays)
    if s.server == server && s.tunnel_port != 0 && port == s.tunnel_port {
        return err(
            StatusCode::BAD_REQUEST,
            &format!(
                "port {} is used by this link's own hidden tunnel on that server; pick another one",
                port
            ),
        );
    }
    let changed = s.server != server || s.domain != domain || s.port != port;
    // live: a program on that server already listens there (the subscription listener itself does not count)
    if s.server != server || s.port != port {
        if let Some(e) = crate::agents::port_busy(&app, &server, port, false, &[]) {
            return err(StatusCode::CONFLICT, &e);
        }
    }
    if s.server != server || s.tunnel_port == 0 || taken.contains(&s.tunnel_port) {
        s.tunnel_port = (TUNNEL_PORT..TUNNEL_PORT + 100)
            .find(|p| !taken.contains(p) && *p != port)
            .unwrap_or(TUNNEL_PORT);
    }
    if s.token.is_empty() {
        s.token = sha256_hex(&rand_token(40))[..40].to_string();
    }
    s.server = server;
    s.domain = domain;
    s.port = port;
    if changed {
        s.ready = false;
    }
    save(&app, &s);
    crate::tunnelapi::wake();
    Json(json!({ "ok": true })).into_response()
}

// ------------------------------------------------------------------ the listener (run by the agent)

const CACHE: &str = "/var/lib/kanki/subsrv.json";
/// marks the listener as a user of its domain's certificate (it reloads a renewed one by itself)
const SSL_USER: &str = "kanki-subsrv";

/// The HTTPS listener of the agent: started, changed and stopped from the panel's answer.
#[derive(Default)]
pub struct Runner {
    cfg: Option<SubCfg>,
    task: Option<tokio::task::JoinHandle<()>>,
    acme: Option<tokio::task::JoinHandle<()>>,
    status: Arc<Mutex<Value>>,
}

impl Runner {
    /// The last config the panel sent (kept on disk, so the link works after a reboot without the panel).
    pub async fn from_disk() -> Runner {
        let mut r = Runner::default();
        match std::fs::read_to_string(CACHE) {
            Ok(t) => match serde_json::from_str::<SubCfg>(&t) {
                Ok(c) => r.apply(Some(c)).await,
                Err(e) => eprintln!("subscription: {} is not readable: {}", CACHE, e),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => eprintln!("subscription: {}: {}", CACHE, e),
        }
        r
    }

    /// Stops a listener task and waits until it is gone (its port is free for the next one)
    async fn stop(t: Option<tokio::task::JoinHandle<()>>) {
        if let Some(t) = t {
            t.abort();
            if let Err(e) = t.await {
                if !e.is_cancelled() {
                    eprintln!("subscription: the listener ended with {}", e);
                }
            }
        }
    }

    pub async fn apply(&mut self, want: Option<SubCfg>) {
        if want == self.cfg {
            return;
        }
        Self::stop(self.task.take()).await;
        Self::stop(self.acme.take()).await;
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = Value::Null;
        match &want {
            Some(c) => {
                eprintln!("subscription: https://{}:{}", c.domain, c.port);
                // the relay key is in it: only root reads it
                match serde_json::to_string(c) {
                    Ok(t) => {
                        if let Err(e) = crate::util::write_private(CACHE, &t) {
                            eprintln!("subscription: {} could not be written: {}", CACHE, e);
                        }
                    }
                    Err(e) => eprintln!("subscription: {}", e),
                }
                self.task = Some(if c.passthrough.is_empty() {
                    tokio::spawn(serve(c.clone(), self.status.clone()))
                } else {
                    tokio::spawn(serve_pass(c.clone(), self.status.clone()))
                });
                if c.acme {
                    self.acme = Some(tokio::spawn(acme_serve(
                        c.domain.clone(),
                        c.upstream.clone(),
                        self.status.clone(),
                    )));
                }
            }
            None => crate::sys::remove(std::path::Path::new(CACHE)),
        }
        // the old listener's port is closed and its certificate is no longer renewed here
        if let Some(old) = &self.cfg {
            let same_domain = want
                .as_ref()
                .map(|w| w.domain == old.domain)
                .unwrap_or(false);
            let (d, keep) = (old.domain.clone(), want.as_ref().map(|w| w.port));
            let acme_off = !want.as_ref().map(|w| w.acme).unwrap_or(false);
            let done = tokio::task::spawn_blocking(move || {
                if acme_off {
                    crate::fw::close("subsrv-acme");
                }
                match keep {
                    Some(p) => crate::fw::sync("subsrv", vec![crate::fw::rule(p, false)]),
                    None => crate::fw::close("subsrv"),
                }
                if !same_domain {
                    crate::certbot::forget(&d, SSL_USER);
                }
            })
            .await;
            if let Err(e) = done {
                eprintln!("subscription: closing the old listener: {}", e);
            }
        }
        self.cfg = want;
    }

    /// Null when there is no listener here
    pub fn status(&self) -> Value {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

fn acceptor(domain: &str) -> Result<tokio_rustls::TlsAcceptor, String> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let (cf, kf) = crate::certbot::files(domain);
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(&cf)
        .map_err(|e| format!("{}: {:?}", cf, e))?
        .filter_map(|c| c.ok())
        .collect();
    if certs.is_empty() {
        return Err(format!("no certificate in {}", cf));
    }
    let key = PrivateKeyDer::from_pem_file(&kf).map_err(|e| format!("{}: {:?}", kf, e))?;
    let mut c = rustls::ServerConfig::builder_with_provider(crate::util::tls_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| e.to_string())?;
    c.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(tokio_rustls::TlsAcceptor::from(Arc::new(c)))
}

fn cert_stamp(domain: &str) -> Option<std::time::SystemTime> {
    std::fs::metadata(crate::certbot::files(domain).0)
        .and_then(|m| m.modified())
        .ok()
}

async fn serve(c: SubCfg, status: Arc<Mutex<Value>>) {
    let set = |active: bool, ssl: bool, error: &str| {
        let mut v = json!({ "active": active, "ssl": ssl, "domain": c.domain, "port": c.port, "error": error });
        // when the certificate ends and why it was not renewed: an expired one looked healthy before
        if let (Some(o), Value::Object(h)) = (v.as_object_mut(), crate::certbot::health(&c.domain))
        {
            o.extend(h);
        }
        *status.lock().unwrap_or_else(|e| e.into_inner()) = v;
    };
    loop {
        // SSL first: certbot frees port 80 by itself, and waits after a failure before it tries again
        let d = c.domain.clone();
        let r = tokio::task::spawn_blocking(move || crate::certbot::ensure(&d, &[SSL_USER]))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        let acc = match r.and_then(|_| acceptor(&c.domain)) {
            Ok(a) => a,
            Err(e) => {
                set(false, false, &e);
                tokio::time::sleep(Duration::from_secs(60)).await;
                continue;
            }
        };
        let l = match tokio::net::TcpListener::bind(("0.0.0.0", c.port)).await {
            Ok(l) => l,
            Err(e) => {
                set(false, true, &format!("port {}: {}", c.port, e));
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            }
        };
        let port = c.port;
        if let Err(e) = tokio::task::spawn_blocking(move || {
            crate::fw::sync("subsrv", vec![crate::fw::rule(port, false)])
        })
        .await
        {
            eprintln!("subscription: firewall: {}", e);
        }
        set(true, true, "");
        let mut acc = acc;
        let mut stamp = cert_stamp(&c.domain);
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        let mut ticks: u64 = 0;
        let busy = Arc::new(tokio::sync::Semaphore::new(1024));
        loop {
            tokio::select! {
                a = l.accept() => {
                    let (tcp, peer) = match a {
                        Ok(x) => x,
                        Err(e) => {
                            accept_failed("subscription", &e).await;
                            continue;
                        }
                    };
                    let Ok(permit) = busy.clone().try_acquire_owned() else { continue };
                    let (acc, up, key) = (acc.clone(), c.upstream.clone(), c.relay_key.clone());
                    tokio::spawn(async move {
                        match handle(tcp, peer.ip().to_string(), acc, &up, &key).await {
                            Err(e) if e != HUNG_UP => {
                                eprintln!("subscription: {}: {}", peer.ip(), e)
                            }
                            _ => {}
                        }
                        drop(permit);
                    });
                }
                _ = tick.tick() => {
                    ticks += 1;
                    if ticks.is_multiple_of(30) {
                        // close to its end: renew now (certbot's own timer cannot answer Let's Encrypt
                        // while nothing listens on port 80), then show the new date or the reason
                        let d = c.domain.clone();
                        if let Err(e) = tokio::task::spawn_blocking(move || crate::certbot::renew_if_due(&d)).await {
                            eprintln!("subscription: renewal: {}", e);
                        }
                        let d = c.domain.clone();
                        let h = tokio::task::spawn_blocking(move || crate::certbot::health(&d)).await.unwrap_or(Value::Null);
                        if let (Value::Object(o), Value::Object(h)) = (&mut *status.lock().unwrap_or_else(|e| e.into_inner()), h) {
                            o.extend(h);
                        }
                    }
                    // a renewed certificate: new connections get it
                    let now = cert_stamp(&c.domain);
                    if now != stamp {
                        match acceptor(&c.domain) {
                            Ok(a) => {
                                acc = a;
                                stamp = now;
                                eprintln!("subscription: certificate of {} reloaded", c.domain);
                            }
                            Err(e) => eprintln!("subscription: {}", e),
                        }
                    }
                }
            }
        }
    }
}

/// true for the paths served on the Iran server
pub fn allowed_path(target: &str) -> bool {
    let path = target.split('?').next().unwrap_or("");
    if path.contains("..") || path.contains("//") || path.contains('%') || path.contains('\\') {
        return false;
    }
    if crate::subdomain::PUBLIC_DL.contains(&path) {
        return true;
    }
    // the admin API's own root too (`/tg/api/admin` without the slash)
    let private = PRIVATE
        .iter()
        .any(|p| path.starts_with(p) || path == p.trim_end_matches('/'));
    !private && PUBLIC.iter().any(|p| path.starts_with(p))
}

/// The request head sent on to the panel and the length of the body that follows it (0 = none), or None when it
/// is not a subscription request. GET / HEAD on every public path; POST only on the app API (`/api/app/`) and the
/// mini app's API (`/tg/api/`, never its admins') with a `Content-Length` of at most `APP_BODY_MAX` (no chunked body). One request per connection: the panel closes it
/// after the answer, so a second request cannot slip through.
pub fn proxy_head(head: &str, client: &str, key: &str) -> Option<(String, usize)> {
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target, ver) = (first.next()?, first.next()?, first.next()?);
    let post = method == "POST" && POST_TO.iter().any(|p| target.starts_with(p));
    if first.next().is_some()
        || !(method == "GET" || method == "HEAD" || post)
        || !ver.starts_with("HTTP/1.")
        || !allowed_path(target)
    {
        return None;
    }
    let (mut body, mut seen_cl) = (0usize, false);
    let mut out = format!("{} {} {}\r\n", method, target, ver);
    for l in lines.filter(|l| !l.is_empty()) {
        // a bare CR or LF inside a line is a line break to the panel's HTTP parser: it would carry a header
        // past the filter below (an X-Forwarded-For of the sender's choosing skips the request limits)
        if l.starts_with(' ') || l.starts_with('\t') || l.contains('\n') || l.contains('\r') {
            return None;
        }
        let name = l
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if post && name == "transfer-encoding" {
            return None;
        }
        if post && name == "content-length" {
            // a second length (even after a first of 0) is a request smuggled behind this one
            if seen_cl {
                return None;
            }
            seen_cl = true;
            let n: usize = l
                .split_once(':')
                .map(|x| x.1.trim())
                .unwrap_or("")
                .parse()
                .ok()?;
            if n > APP_BODY_MAX {
                return None;
            }
            body = n;
            continue;
        }
        if [
            "connection",
            "keep-alive",
            "proxy-connection",
            "upgrade",
            "x-forwarded-for",
            "x-forwarded-proto",
            "x-real-ip",
            "forwarded",
            "te",
            "transfer-encoding",
            "content-length",
            RELAY_HEADER,
        ]
        .contains(&name.as_str())
        {
            continue;
        }
        out.push_str(l);
        out.push_str("\r\n");
    }
    out.push_str(&format!(
        "X-Forwarded-For: {}\r\nX-Forwarded-Proto: https\r\n",
        client
    ));
    // 3.69: the client's address signed for the panel, so its limits count each client, not the relay
    if !key.is_empty() {
        out.push_str(&format!(
            "X-Kanki-Relay: {}\r\n",
            relay_header(key, client, method, target, crate::util::now())
        ));
    }
    if post {
        out.push_str(&format!("Content-Length: {}\r\n", body));
    }
    out.push_str("Connection: close\r\n\r\n");
    Some((out, body))
}

async fn handle(
    tcp: tokio::net::TcpStream,
    client: String,
    acc: tokio_rustls::TlsAcceptor,
    upstream: &str,
    key: &str,
) -> Result<(), String> {
    let tls = tokio::time::timeout(Duration::from_secs(10), acc.accept(tcp))
        .await
        .map_err(|_| "tls timeout")?
        .map_err(|e| e.to_string())?;
    relay(tls, client, upstream, key).await
}

/// Longest a relayed answer may take, and longest it may stay silent (a client that stops reading cannot
/// hold a slot of the relay)
const ANSWER_MAX: Duration = Duration::from_secs(600);
const IDLE_MAX: Duration = Duration::from_secs(60);
/// Longest one write may wait for the other side to read
const WRITE_MAX: Duration = Duration::from_secs(15);

/// An error of `accept()` (out of file handles, a connection reset before it was taken): logged, and the loop
/// waits a moment instead of spinning on it
async fn accept_failed(what: &str, e: &std::io::Error) {
    eprintln!("{}: accept: {}", what, e);
    tokio::time::sleep(Duration::from_millis(100)).await;
}

/// `b` written to `w`, which must read it within `WRITE_MAX`
async fn write_in_time<W: tokio::io::AsyncWrite + Unpin>(
    w: &mut W,
    b: &[u8],
) -> Result<(), String> {
    match tokio::time::timeout(WRITE_MAX, w.write_all(b)).await {
        Ok(r) => r.map_err(|e| e.to_string()),
        Err(_) => Err("the other side stopped reading".into()),
    }
}

/// The relay's own short answer (`code`), then the end of the connection
async fn refuse<S: tokio::io::AsyncWrite + Unpin>(c: &mut S, code: &str) -> Result<(), String> {
    let r = format!("HTTP/1.1 {}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", code, code.len(), code);
    write_in_time(c, r.as_bytes()).await?;
    match tokio::time::timeout(WRITE_MAX, c.shutdown()).await {
        Ok(r) => r.map_err(|e| e.to_string()),
        Err(_) => Err("the client did not take the end".into()),
    }
}

/// A connection that ends before it asked for anything (a scanner, a browser's spare connection): not a fault, never logged
pub(crate) const HUNG_UP: &str = "closed before a request";

/// One request of an app or browser, already past TLS: its head (paths and headers checked by `proxy_head`,
/// every app header kept: X-Kanki-Sub, X-Kanki-Device, X-Kanki-Seal, Authorization) goes to the panel, the
/// answer comes back byte for byte (no redirect, no rewrite)
pub(crate) async fn relay<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    mut tls: S,
    client: String,
    upstream: &str,
    key: &str,
) -> Result<(), String> {
    // the request head
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 4096];
    let end = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                return Ok(i + 4);
            }
            if buf.len() > 16384 {
                return Err("head too big".to_string());
            }
            let n = tls.read(&mut tmp).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return Err(if buf.is_empty() { HUNG_UP } else { "closed" }.to_string());
            }
            buf.extend_from_slice(&tmp[..n]);
        }
    })
    .await
    .map_err(|_| "read timeout")??;
    let Some((head, body_len)) = std::str::from_utf8(&buf[..end])
        .ok()
        .and_then(|h| proxy_head(h, &client, key))
    else {
        return refuse(&mut tls, "404 Not Found").await;
    };
    // 3.77.1: the app API's small POST body (what came with the head, then the rest, never more than declared)
    let mut body: Vec<u8> = buf[end..].iter().copied().take(body_len).collect();
    if body.len() < body_len {
        let more = tokio::time::timeout(Duration::from_secs(20), async {
            while body.len() < body_len {
                let n = tls.read(&mut tmp).await.map_err(|e| e.to_string())?;
                if n == 0 {
                    return Err("closed".to_string());
                }
                body.extend_from_slice(&tmp[..n.min(body_len - body.len())]);
            }
            Ok(())
        })
        .await;
        if !matches!(more, Ok(Ok(()))) {
            return refuse(&mut tls, "400 Bad Request").await;
        }
    }
    let mut up = match tokio::time::timeout(
        Duration::from_secs(10),
        tokio::net::TcpStream::connect(upstream),
    )
    .await
    {
        Ok(Ok(s)) => s,
        _ => {
            refuse(&mut tls, "502 Bad Gateway").await?;
            return Err("the tunnel to the panel is down".into());
        }
    };
    write_in_time(&mut up, head.as_bytes()).await?;
    if !body.is_empty() {
        write_in_time(&mut up, &body).await?;
    }
    // the answer goes back as it comes; nothing more is sent to the panel
    let (mut ur, _uw) = up.into_split();
    let copied = tokio::time::timeout(ANSWER_MAX, async {
        let mut buf = vec![0u8; 16 << 10];
        loop {
            let n = match tokio::time::timeout(IDLE_MAX, ur.read(&mut buf)).await {
                Ok(Ok(0)) => return Ok(()),
                Ok(Ok(n)) => n,
                Ok(Err(e)) => return Err(e.to_string()),
                Err(_) => return Err("the panel went silent".to_string()),
            };
            write_in_time(&mut tls, &buf[..n]).await?;
        }
    })
    .await
    .map_err(|_| "answer took too long".to_string())
    .and_then(|r| r);
    if let Err(e) = tls.shutdown().await {
        if copied.is_ok() {
            return Err(e.to_string());
        }
    }
    copied
}

// ------------------------------------------------------------------ 3.72: TLS passthrough (zero-knowledge Iran relay)
//
// The Iran server no longer terminates TLS. It reads only the TLS ClientHello's server name (to drop strangers), puts a
// PROXY protocol v2 header with the client's address in front, and sends the encrypted bytes through the hidden tunnel
// to a TLS listener of the panel (loopback only, reached only through that tunnel, whose token authenticates the Iran
// server). The panel holds the certificate of the subscription domain (Let's Encrypt over the Iran server's port 80,
// which forwards only `/.well-known/acme-challenge/`), opens TLS, and sends the request on as before with the client's
// address signed (`relay`), so its limits count each client. The Iran server never sees a code, a header or a cookie.
//
// Rollout: the panel offers the new mode only to an agent of `PASS_FROM` or later; until the panel's own certificate
// for the domain exists, the agent keeps the HMAC termination (and also relays port 80 for Let's Encrypt), then the
// panel's answer switches it to passthrough. An older agent keeps the HMAC termination, which the panel still accepts.

/// the first agent version that relays TLS untouched and Let's Encrypt's port 80
pub const PASS_FROM: &str = "3.72.0";
/// on the Iran server: the hidden tunnel's local port that leads to the panel's TLS listener
const LOCAL_TLS_PORT: u16 = 10856;
/// on the panel: its TLS listener for the relay (loopback, reached only through the hidden tunnel)
pub const PANEL_TLS_PORT: u16 = 10857;

/// a.b.c >= b.b.c (a missing or odd part is 0)
fn ver_ge(a: &str, b: &str) -> bool {
    let p = |v: &str| {
        v.trim_start_matches('v')
            .split(['.', '-'])
            .take(3)
            .map(|x| x.parse::<u64>().unwrap_or(0))
            .collect::<Vec<_>>()
    };
    p(a) >= p(b)
}

/// Does the Iran server's agent relay TLS untouched (reported version `PASS_FROM` or later)?
fn agent_passes(sid: &str) -> bool {
    crate::agents::agent_state(sid)
        .map(|x| ver_ge(&x.1, PASS_FROM))
        .unwrap_or(false)
}

/// The panel's own certificate of the subscription domain exists and has more than 3 days left
fn panel_cert_ok(domain: &str) -> bool {
    crate::certbot::have(domain)
        && crate::certbot::not_after(domain)
            .map(|e| e > crate::util::now() + 3 * 86400)
            .unwrap_or(false)
}

/// The mode of the relay: "passthrough", "acme" (the agent relays port 80 while the panel takes its certificate) or
/// "terminate" (the HMAC termination of 3.69, for an older agent)
pub fn mode(s: &SubIran) -> &'static str {
    if !on(s) || !agent_passes(&s.server) {
        "terminate"
    } else if panel_cert_ok(&s.domain) {
        "passthrough"
    } else {
        "acme"
    }
}

/// PROXY protocol v2 header: PROXY command, TCP over IPv4 or IPv6, `src` -> `dst`
pub fn proxy_v2(src: std::net::SocketAddr, dst: std::net::SocketAddr) -> Vec<u8> {
    let mut v = b"\r\n\r\n\0\r\nQUIT\n".to_vec();
    v.push(0x21);
    match (src, dst) {
        (std::net::SocketAddr::V4(a), std::net::SocketAddr::V4(b)) => {
            v.push(0x11);
            v.extend_from_slice(&12u16.to_be_bytes());
            v.extend_from_slice(&a.ip().octets());
            v.extend_from_slice(&b.ip().octets());
            v.extend_from_slice(&a.port().to_be_bytes());
            v.extend_from_slice(&b.port().to_be_bytes());
        }
        _ => {
            let six = |x: std::net::SocketAddr| match x {
                std::net::SocketAddr::V4(a) => a.ip().to_ipv6_mapped(),
                std::net::SocketAddr::V6(a) => *a.ip(),
            };
            v.push(0x21);
            v.extend_from_slice(&36u16.to_be_bytes());
            v.extend_from_slice(&six(src).octets());
            v.extend_from_slice(&six(dst).octets());
            v.extend_from_slice(&src.port().to_be_bytes());
            v.extend_from_slice(&dst.port().to_be_bytes());
        }
    }
    v
}

/// Reads a PROXY protocol v2 header and gives the client's address (an IPv4-mapped IPv6 address as IPv4). Only the
/// PROXY command over TCP is taken: LOCAL, UDP, UNIX, v1 text or anything malformed is an error (the connection drops).
pub async fn read_proxy_v2<R: tokio::io::AsyncRead + Unpin>(
    r: &mut R,
) -> Result<std::net::IpAddr, String> {
    let mut h = [0u8; 16];
    r.read_exact(&mut h).await.map_err(|e| e.to_string())?;
    if &h[..12] != b"\r\n\r\n\0\r\nQUIT\n" || h[12] != 0x21 {
        return Err("not a PROXY v2 header".into());
    }
    let len = u16::from_be_bytes([h[14], h[15]]) as usize;
    if len > 216 {
        return Err("PROXY header too long".into());
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await.map_err(|e| e.to_string())?;
    match h[13] {
        0x11 if len >= 12 => Ok(std::net::IpAddr::from([body[0], body[1], body[2], body[3]])),
        0x21 if len >= 36 => {
            let mut a = [0u8; 16];
            a.copy_from_slice(&body[..16]);
            let ip = std::net::Ipv6Addr::from(a);
            Ok(ip
                .to_ipv4_mapped()
                .map(std::net::IpAddr::V4)
                .unwrap_or(std::net::IpAddr::V6(ip)))
        }
        _ => Err("PROXY header: only TCP over IPv4 / IPv6".into()),
    }
}

/// How long a client may take to send its whole ClientHello
const HELLO_WAIT: Duration = Duration::from_secs(10);

/// The ClientHello bytes and the server name it asks for: a hello over several records, at most one full record,
/// within `HELLO_WAIT`. None = not TLS, broken, too big or too slow.
async fn read_hello(s: &mut tokio::net::TcpStream) -> Option<(Vec<u8>, String)> {
    use crate::sni::{client_hello_sni, Hello, MAX_HELLO};
    let mut buf = Vec::with_capacity(2048);
    let f = async {
        let mut tmp = [0u8; 4096];
        loop {
            let n = s.read(&mut tmp).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&tmp[..n]);
            match client_hello_sni(&buf) {
                Hello::Name(name) => return Some(name),
                Hello::More if buf.len() < MAX_HELLO => continue,
                _ => return None,
            }
        }
    };
    let name = tokio::time::timeout(HELLO_WAIT, f).await.ok()??;
    Some((buf, name))
}

/// One client on the Iran server in passthrough mode: its ClientHello must name the subscription domain; then the
/// PROXY header and every byte go to the panel's TLS listener, and back, untouched (never decrypted here).
pub(crate) async fn pass_one(
    mut tcp: tokio::net::TcpStream,
    domain: &str,
    upstream: &str,
) -> Result<(), String> {
    let peer = tcp.peer_addr().map_err(|e| e.to_string())?;
    let local = tcp.local_addr().map_err(|e| e.to_string())?;
    let Some((hello, name)) = read_hello(&mut tcp).await else {
        return Err("no TLS hello".into());
    };
    if name != domain.trim().to_ascii_lowercase() {
        return Err("another server name".into());
    }
    let mut up = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::net::TcpStream::connect(upstream),
    )
    .await
    .map_err(|_| "panel timeout")?
    .map_err(|e| e.to_string())?;
    let mut first = proxy_v2(peer, local);
    first.extend_from_slice(&hello);
    write_in_time(&mut up, &first).await?;
    match tokio::time::timeout(ANSWER_MAX, splice(&mut tcp, &mut up)).await {
        Ok(r) => r,
        Err(_) => Err("connection took too long".into()),
    }
}

/// Both directions of two connections, until both ended; nothing moving either way for `IDLE_MAX` ends it (a
/// client that opens and goes silent cannot hold a slot), and each write must be taken within `WRITE_MAX`
async fn splice(
    a: &mut tokio::net::TcpStream,
    b: &mut tokio::net::TcpStream,
) -> Result<(), String> {
    let (mut ar, mut aw) = a.split();
    let (mut br, mut bw) = b.split();
    let (mut x, mut y) = (vec![0u8; 16 << 10], vec![0u8; 16 << 10]);
    let (mut a_open, mut b_open) = (true, true);
    while a_open || b_open {
        tokio::select! {
            r = ar.read(&mut x), if a_open => match r.map_err(|e| e.to_string())? {
                0 => {
                    a_open = false;
                    end_write(&mut bw).await?;
                }
                n => write_in_time(&mut bw, &x[..n]).await?,
            },
            r = br.read(&mut y), if b_open => match r.map_err(|e| e.to_string())? {
                0 => {
                    b_open = false;
                    end_write(&mut aw).await?;
                }
                n => write_in_time(&mut aw, &y[..n]).await?,
            },
            _ = tokio::time::sleep(IDLE_MAX) => return Err("the connection went silent".into()),
        }
    }
    Ok(())
}

/// Ends the sending side (the other end already closed it is not an error)
async fn end_write<W: tokio::io::AsyncWrite + Unpin>(w: &mut W) -> Result<(), String> {
    match tokio::time::timeout(WRITE_MAX, w.shutdown()).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotConnected => Ok(()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("the other side did not take the end".into()),
    }
}

/// Let's Encrypt on the Iran server's port 80: only `GET /.well-known/acme-challenge/<token>` goes on to the panel
/// (plain HTTP through the hidden tunnel; the panel answers from its webroot); anything else gets 404
pub(crate) async fn acme_one<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    mut c: S,
    domain: &str,
    upstream: &str,
) -> Result<(), String> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let read = tokio::time::timeout(Duration::from_secs(5), async {
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            if buf.len() > 4096 {
                return Err("head too big".to_string());
            }
            let n = c.read(&mut tmp).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("closed".to_string());
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        Ok(())
    })
    .await;
    let token = match read {
        Ok(Ok(())) => std::str::from_utf8(&buf).ok().and_then(|h| {
            let mut f = h.lines().next()?.split(' ');
            let (m, t) = (f.next()?, f.next()?);
            let tok = t.strip_prefix("/.well-known/acme-challenge/")?;
            (m == "GET"
                && !tok.is_empty()
                && tok.len() <= 128
                && tok
                    .bytes()
                    .all(|x| x.is_ascii_alphanumeric() || x == b'-' || x == b'_'))
            .then(|| tok.to_string())
        }),
        _ => None,
    };
    let Some(tok) = token else {
        return refuse(&mut c, "404 Not Found").await;
    };
    let mut up = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::net::TcpStream::connect(upstream),
    )
    .await
    .map_err(|_| "panel timeout")?
    .map_err(|e| e.to_string())?;
    write_in_time(
        &mut up,
        format!(
            "GET /.well-known/acme-challenge/{} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            tok, domain
        )
        .as_bytes(),
    )
    .await?;
    let mut ans = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(10),
        (&mut up).take(65536).read_to_end(&mut ans),
    )
    .await
    .map_err(|_| "panel silent")?
    .map_err(|e| e.to_string())?;
    write_in_time(&mut c, &ans).await?;
    end_write(&mut c).await
}

/// The relay's port 80 for Let's Encrypt (agent): runs while the panel wants it; an error (port 80 taken) is reported
async fn acme_serve(domain: String, upstream: String, status: Arc<Mutex<Value>>) {
    // port 80 may be held for a while (certbot's own check, a web server being stopped): tried again each 30 s
    let l = loop {
        match tokio::net::TcpListener::bind(("0.0.0.0", 80)).await {
            Ok(l) => break l,
            Err(e) => {
                if let Value::Object(o) = &mut *status.lock().unwrap_or_else(|e| e.into_inner()) {
                    o.insert("acme".into(), json!(format!("port 80: {}", e)));
                }
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        }
    };
    if let Err(e) = tokio::task::spawn_blocking(|| {
        crate::fw::sync("subsrv-acme", vec![crate::fw::rule(80, false)])
    })
    .await
    {
        eprintln!("subscription: firewall: {}", e);
    }
    if let Value::Object(o) = &mut *status.lock().unwrap_or_else(|e| e.into_inner()) {
        o.insert("acme".into(), json!("on"));
    }
    let busy = Arc::new(tokio::sync::Semaphore::new(64));
    loop {
        let c = match l.accept().await {
            Ok((c, _)) => c,
            Err(e) => {
                accept_failed("subscription: port 80", &e).await;
                continue;
            }
        };
        let Ok(permit) = busy.clone().try_acquire_owned() else {
            continue;
        };
        let (d, u) = (domain.clone(), upstream.clone());
        tokio::spawn(async move {
            if let Err(e) = acme_one(c, &d, &u).await {
                eprintln!("subscription: port 80: {}", e);
            }
            drop(permit);
        });
    }
}

/// The agent in passthrough mode: no certificate here, the encrypted connections go to the panel
async fn serve_pass(c: SubCfg, status: Arc<Mutex<Value>>) {
    // the certificate this server took before is not needed (or renewed) any more
    let d = c.domain.clone();
    if let Err(e) = tokio::task::spawn_blocking(move || crate::certbot::forget(&d, SSL_USER)).await
    {
        eprintln!("subscription: {}", e);
    }
    loop {
        let l = match tokio::net::TcpListener::bind(("0.0.0.0", c.port)).await {
            Ok(l) => l,
            Err(e) => {
                *status.lock().unwrap_or_else(|e| e.into_inner()) = json!({ "active": false, "ssl": true, "mode": "passthrough", "domain": c.domain, "port": c.port, "error": format!("port {}: {}", c.port, e) });
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            }
        };
        let port = c.port;
        if let Err(e) = tokio::task::spawn_blocking(move || {
            crate::fw::sync("subsrv", vec![crate::fw::rule(port, false)])
        })
        .await
        {
            eprintln!("subscription: firewall: {}", e);
        }
        *status.lock().unwrap_or_else(|e| e.into_inner()) = json!({ "active": true, "ssl": true, "mode": "passthrough", "domain": c.domain, "port": c.port, "error": "" });
        let busy = Arc::new(tokio::sync::Semaphore::new(1024));
        loop {
            let tcp = match l.accept().await {
                Ok((t, _)) => t,
                Err(e) => {
                    accept_failed("subscription", &e).await;
                    continue;
                }
            };
            let Ok(permit) = busy.clone().try_acquire_owned() else {
                continue;
            };
            let (d, up) = (c.domain.clone(), c.passthrough.clone());
            tokio::spawn(async move {
                if let Err(e) = pass_one(tcp, &d, &up).await {
                    if e != "another server name" {
                        eprintln!("subscription: {}", e);
                    }
                }
                drop(permit);
            });
        }
    }
}

// ------------------------------------------------------------------ the panel's side of the passthrough

/// The panel's TLS listener for the relay: only from this machine (the hidden tunnel delivers here), a PROXY v2 header
/// first (5 s), then TLS with the panel's certificate of the subscription domain, then the request like any relayed one
async fn panel_tls_one(
    app: Arc<App>,
    tcp: tokio::net::TcpStream,
    acc: tokio_rustls::TlsAcceptor,
) -> Result<(), String> {
    let peer = tcp.peer_addr().map_err(|e| e.to_string())?;
    let (host, port) = panel_target(&app);
    // the pinned allowlist: only the local end of the authenticated hidden tunnel reaches this port
    let allowed = peer.ip().is_loopback()
        || host
            .parse::<std::net::IpAddr>()
            .map(|h| h == peer.ip())
            .unwrap_or(false);
    if !allowed {
        return Err(format!("{} is not the relay's tunnel", peer.ip()));
    }
    let mut tcp = tcp;
    let client = tokio::time::timeout(Duration::from_secs(5), read_proxy_v2(&mut tcp))
        .await
        .map_err(|_| "PROXY header timeout")??;
    let tls = tokio::time::timeout(Duration::from_secs(10), acc.accept(tcp))
        .await
        .map_err(|_| "tls timeout")?
        .map_err(|e| e.to_string())?;
    let key = relay_key(&settings(&app));
    relay(
        tls,
        client.to_string(),
        &crate::util::host_port(&host, port),
        &key,
    )
    .await
}

/// Runs on the panel: takes the certificate of the subscription domain through the relay's port 80, and listens for
/// the relay's encrypted connections while the relay is in passthrough (or about to be). Checked every minute.
pub async fn panel_loop(app: Arc<App>) {
    let acc: Arc<std::sync::RwLock<Option<tokio_rustls::TlsAcceptor>>> =
        Arc::new(std::sync::RwLock::new(None));
    let mut listening: Option<tokio::task::JoinHandle<()>> = None;
    let mut stamp: Option<(String, Option<std::time::SystemTime>)> = None;
    let mut tick = tokio::time::interval(Duration::from_secs(60));
    loop {
        tick.tick().await;
        let s = settings(&app);
        let m = mode(&s);
        // the panel is moving to another server: no certificate is taken here meanwhile
        if crate::migrate::frozen() {
            continue;
        }
        if m == "terminate" {
            if let Some(t) = listening.take() {
                t.abort();
            }
            continue;
        }
        if !panel_cert_ok(&s.domain) {
            let d = s.domain.clone();
            match tokio::task::spawn_blocking(move || crate::certbot::ensure_webroot(&d, SSL_USER))
                .await
            {
                Ok(Ok(())) => {}
                Ok(Err(e)) => eprintln!("subscription relay: {}", e),
                Err(e) => eprintln!("subscription relay: {}", e),
            }
        }
        if !crate::certbot::have(&s.domain) {
            continue;
        }
        // a new or renewed certificate: new connections get it
        let now = cert_stamp(&s.domain);
        if stamp.as_ref() != Some(&(s.domain.clone(), now)) {
            match acceptor(&s.domain) {
                Ok(a) => {
                    *acc.write().unwrap_or_else(|e| e.into_inner()) = Some(a);
                    stamp = Some((s.domain.clone(), now));
                }
                Err(e) => {
                    eprintln!("subscription relay: {}", e);
                    continue;
                }
            }
        }
        if listening.as_ref().map(|t| t.is_finished()).unwrap_or(true) {
            let (host, _) = panel_target(&app);
            let l = match tokio::net::TcpListener::bind((host.as_str(), PANEL_TLS_PORT)).await {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("subscription relay: {}:{}: {}", host, PANEL_TLS_PORT, e);
                    continue;
                }
            };
            let (a2, acc2) = (app.clone(), acc.clone());
            listening = Some(tokio::spawn(async move {
                let busy = Arc::new(tokio::sync::Semaphore::new(1024));
                loop {
                    let tcp = match l.accept().await {
                        Ok((t, _)) => t,
                        Err(e) => {
                            accept_failed("subscription relay", &e).await;
                            continue;
                        }
                    };
                    let Some(a) = acc2.read().unwrap_or_else(|e| e.into_inner()).clone() else {
                        continue;
                    };
                    let Ok(permit) = busy.clone().try_acquire_owned() else {
                        continue;
                    };
                    let app = a2.clone();
                    tokio::spawn(async move {
                        match panel_tls_one(app, tcp, a).await {
                            Err(e) if e != HUNG_UP => eprintln!("subscription relay: {}", e),
                            _ => {}
                        }
                        drop(permit);
                    });
                }
            }));
        }
    }
}

/// `GET /.well-known/acme-challenge/<token>`: the panel's answer to Let's Encrypt for the relay's domain (the Iran
/// server's port 80 forwards only these requests here)
async fn acme_challenge(axum::extract::Path(token): axum::extract::Path<String>) -> Response {
    match crate::certbot::challenge(&format!("/.well-known/acme-challenge/{}", token)) {
        Some(t) => ([(axum::http::header::CONTENT_TYPE, "text/plain")], t).into_response(),
        None => (StatusCode::NOT_FOUND, "").into_response(),
    }
}

#[cfg(test)]
mod pass_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const NAME: &str = "sub.example.test";

    #[tokio::test]
    async fn proxy_v2_carries_the_client_and_nothing_else_is_taken() {
        let a: std::net::SocketAddr = "203.0.113.9:51000".parse().unwrap();
        let b: std::net::SocketAddr = "198.51.100.2:2053".parse().unwrap();
        let mut h = proxy_v2(a, b);
        h.extend_from_slice(b"rest");
        let mut r = &h[..];
        assert_eq!(
            read_proxy_v2(&mut r).await.unwrap().to_string(),
            "203.0.113.9"
        );
        assert_eq!(r, b"rest", "only the header is read");
        let a6: std::net::SocketAddr = "[2001:db8::7]:1".parse().unwrap();
        let h6 = proxy_v2(a6, b);
        assert_eq!(
            read_proxy_v2(&mut &h6[..]).await.unwrap().to_string(),
            "2001:db8::7"
        );
        // v1 text, LOCAL, UDP, a too long body, a cut one: refused
        assert!(
            read_proxy_v2(&mut &b"PROXY TCP4 1.2.3.4 5.6.7.8 1 2\r\n"[..])
                .await
                .is_err()
        );
        let mut local = proxy_v2(a, b);
        local[12] = 0x20;
        assert!(read_proxy_v2(&mut &local[..]).await.is_err());
        let mut udp = proxy_v2(a, b);
        udp[13] = 0x12;
        assert!(read_proxy_v2(&mut &udp[..]).await.is_err());
        let mut long = proxy_v2(a, b);
        long[14] = 0xff;
        assert!(read_proxy_v2(&mut &long[..]).await.is_err());
        assert!(read_proxy_v2(&mut &proxy_v2(a, b)[..20]).await.is_err());
        assert!(
            ver_ge("3.72.0", PASS_FROM)
                && ver_ge("v3.80.1", PASS_FROM)
                && !ver_ge("3.71.9", PASS_FROM)
                && !ver_ge("", PASS_FROM)
        );
    }

    fn server_tls() -> (
        tokio_rustls::TlsAcceptor,
        rustls::pki_types::CertificateDer<'static>,
    ) {
        let ck = rcgen::generate_simple_self_signed(vec![NAME.to_string()]).unwrap();
        let cert = rustls::pki_types::CertificateDer::from(ck.cert.der().to_vec());
        let key = rustls::pki_types::PrivateKeyDer::Pkcs8(
            rustls::pki_types::PrivatePkcs8KeyDer::from(ck.key_pair.serialize_der()),
        );
        let mut c = rustls::ServerConfig::builder_with_provider(crate::util::tls_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.clone()], key)
            .unwrap();
        c.alpn_protocols = vec![b"http/1.1".to_vec()];
        (tokio_rustls::TlsAcceptor::from(Arc::new(c)), cert)
    }

    fn client(cert: rustls::pki_types::CertificateDer<'static>) -> tokio_rustls::TlsConnector {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert).unwrap();
        let c = rustls::ClientConfig::builder_with_provider(crate::util::tls_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        tokio_rustls::TlsConnector::from(Arc::new(c))
    }

    /// 3.77.1: the app API's POST goes through the relay with its body, byte for byte, and the panel's answer comes back;
    /// a body that never arrives gets 400, never a request to the panel
    #[tokio::test]
    async fn the_relay_passes_an_app_post_with_its_body() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let up = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = up.local_addr().unwrap().to_string();
        let panel = tokio::spawn(async move {
            let (mut s, _) = up.accept().await.unwrap();
            let mut got = Vec::new();
            let mut b = [0u8; 4096];
            loop {
                let n = s.read(&mut b).await.unwrap();
                got.extend_from_slice(&b[..n]);
                let t = String::from_utf8_lossy(&got).to_string();
                if t.contains("\r\n\r\n") && t.ends_with("}") || n == 0 {
                    break;
                }
            }
            s.write_all(b"HTTP/1.1 409 Conflict\r\nContent-Length: 28\r\n\r\n{\"error\":\"already_claimed\"}").await.unwrap();
            String::from_utf8(got).unwrap()
        });
        let (mut client, server) = tokio::io::duplex(1 << 16);
        let relay_task = tokio::spawn(super::relay(
            server,
            "198.51.100.9".into(),
            Box::leak(addr.into_boxed_str()),
            "",
        ));
        let body = r#"{"device_id":"abcdefghijklmnop0123"}"#;
        // the head and only half the body first, the rest a moment later
        client.write_all(format!("POST /api/app/trial HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", body.len(), &body[..10]).as_bytes()).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        client.write_all(&body.as_bytes()[10..]).await.unwrap();
        let mut ans = Vec::new();
        client.read_to_end(&mut ans).await.unwrap();
        let seen = panel.await.unwrap();
        assert!(
            seen.starts_with("POST /api/app/trial HTTP/1.1\r\n") && seen.ends_with(body),
            "{}",
            seen
        );
        assert!(
            seen.contains("X-Forwarded-For: 198.51.100.9\r\n")
                && seen.contains(&format!("Content-Length: {}\r\n", body.len()))
        );
        assert!(String::from_utf8_lossy(&ans).starts_with("HTTP/1.1 409"));
        let _ = relay_task.await;
        // a body that is never sent: 400 from the relay itself
        let (mut c2, s2) = tokio::io::duplex(1 << 16);
        let t2 = tokio::spawn(super::relay(s2, "198.51.100.9".into(), "127.0.0.1:9", ""));
        c2.write_all(b"POST /api/app/trial HTTP/1.1\r\nContent-Length: 30\r\n\r\nshort")
            .await
            .unwrap();
        c2.shutdown().await.unwrap();
        let mut a2 = Vec::new();
        c2.read_to_end(&mut a2).await.unwrap();
        assert!(String::from_utf8_lossy(&a2).starts_with("HTTP/1.1 400"));
        let _ = t2.await;
    }

    /// The Iran relay in passthrough: the panel opens TLS, the relay passes only encrypted bytes after the PROXY
    /// header (no code, no header, no path readable there), a wrong server name or a missing PROXY header gets nothing
    #[tokio::test]
    async fn the_iran_relay_passes_tls_untouched_and_the_panel_answers() {
        // the panel's web listener
        let web = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let web_port = web.local_addr().unwrap().port();
        let app = crate::test_app_env(&[("PANEL_PORT", &web_port.to_string())]);
        let router = crate::api::master_router(app.clone());
        tokio::spawn(async move {
            let _ = axum::serve(
                web,
                router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await;
        });
        save(
            &app,
            &SubIran {
                server: "ir1".into(),
                domain: NAME.into(),
                port: 2053,
                token: "relay-tunnel-token-0123456789".into(),
                ..Default::default()
            },
        );
        let u = app
            .db
            .create_user("passuser", 0.0, 0, 1, "wg", "", "", 0)
            .unwrap();
        // the panel's TLS listener for the relay
        let (acc, cert) = server_tls();
        let ptls = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ptls_addr = ptls.local_addr().unwrap().to_string();
        let a2 = app.clone();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = ptls.accept().await else {
                    break;
                };
                let (app, acc) = (a2.clone(), acc.clone());
                tokio::spawn(async move {
                    let _ = panel_tls_one(app, tcp, acc).await;
                });
            }
        });
        // what goes through the hidden tunnel, recorded on its way (the Iran side of the tunnel)
        let seen = Arc::new(Mutex::new(Vec::<u8>::new()));
        let tap = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let tap_addr = tap.local_addr().unwrap().to_string();
        let (seen2, up) = (seen.clone(), ptls_addr.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut c, _)) = tap.accept().await else {
                    break;
                };
                let (seen, up) = (seen2.clone(), up.clone());
                tokio::spawn(async move {
                    let mut p = tokio::net::TcpStream::connect(&up).await.unwrap();
                    let (mut cr, mut cw) = c.split();
                    let (mut pr, mut pw) = p.split();
                    let to = async {
                        let mut b = [0u8; 4096];
                        loop {
                            let n = cr.read(&mut b).await.unwrap_or(0);
                            if n == 0 {
                                let _ = pw.shutdown().await;
                                break;
                            }
                            seen.lock().unwrap().extend_from_slice(&b[..n]);
                            if pw.write_all(&b[..n]).await.is_err() {
                                break;
                            }
                        }
                    };
                    let back = tokio::io::copy(&mut pr, &mut cw);
                    let _ = tokio::join!(to, back);
                });
            }
        });
        // the Iran server's listener
        let iran = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let iran_addr = iran.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = iran.accept().await else {
                    break;
                };
                let up = tap_addr.clone();
                tokio::spawn(async move {
                    let _ = pass_one(tcp, NAME, &up).await;
                });
            }
        });
        let conn = client(cert);
        let ask = |name: &'static str, req: String| {
            let conn = conn.clone();
            async move {
                let tcp = tokio::net::TcpStream::connect(iran_addr).await.unwrap();
                let sn = rustls::pki_types::ServerName::try_from(name).unwrap();
                let mut t = match conn.connect(sn, tcp).await {
                    Ok(t) => t,
                    Err(_) => return String::new(),
                };
                t.write_all(req.as_bytes()).await.unwrap();
                let mut out = Vec::new();
                let _ = t.read_to_end(&mut out).await;
                String::from_utf8_lossy(&out).to_string()
            }
        };
        let code = u.sub_code();
        let ans = ask(NAME, format!("GET /sub/me HTTP/1.1\r\nHost: {NAME}:2053\r\nUser-Agent: KankiVPN-Android\r\nX-Kanki-Sub: {code}\r\nCookie: secret-cookie\r\n\r\n")).await;
        assert!(
            ans.starts_with("HTTP/1.1 200"),
            "{}",
            &ans[..ans.len().min(200)]
        );
        // the tunnel carried a PROXY header and TLS only: no code, no path, no cookie
        let raw = seen.lock().unwrap().clone();
        assert!(
            raw.starts_with(b"\r\n\r\n\0\r\nQUIT\n"),
            "the PROXY header first"
        );
        let text = String::from_utf8_lossy(&raw);
        assert!(
            !text.contains(&u.code)
                && !text.contains("/sub/me")
                && !text.contains("secret-cookie")
                && !text.contains("X-Kanki-Sub")
        );
        // admin paths still never pass (the panel filters after it opened TLS)
        let admin = ask(NAME, "GET /api/users HTTP/1.1\r\nHost: r\r\n\r\n".into()).await;
        assert!(
            admin.starts_with("HTTP/1.1 404"),
            "{}",
            &admin[..admin.len().min(80)]
        );
        // another server name: the relay drops it before anything reaches the panel
        seen.lock().unwrap().clear();
        assert_eq!(
            ask("other.example.test", "GET /sub/me HTTP/1.1\r\n\r\n".into()).await,
            ""
        );
        assert!(seen.lock().unwrap().is_empty());
        // straight to the panel's TLS listener without a PROXY header: nothing
        let mut raw = tokio::net::TcpStream::connect(&ptls_addr).await.unwrap();
        raw.write_all(b"\x16\x03\x01\x00\x05hello-not-a-proxy-header")
            .await
            .unwrap();
        let mut b = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(8), raw.read_to_end(&mut b)).await;
        assert!(b.is_empty());
    }

    /// The relay's port 80 passes only Let's Encrypt's challenge path on, exactly, to the panel
    #[tokio::test]
    async fn only_acme_challenges_pass_port_80() {
        let up = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up.local_addr().unwrap().to_string();
        let got = Arc::new(Mutex::new(String::new()));
        let g2 = got.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut c, _)) = up.accept().await else {
                    break;
                };
                let mut b = [0u8; 2048];
                let n = c.read(&mut b).await.unwrap_or(0);
                *g2.lock().unwrap() = String::from_utf8_lossy(&b[..n]).to_string();
                let _ = c
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nkey")
                    .await;
            }
        });
        let ask = |req: &'static str| {
            let up = up_addr.clone();
            async move {
                let (mut cli, srv) = tokio::io::duplex(1 << 16);
                let t = tokio::spawn(async move { acme_one(srv, NAME, &up).await });
                cli.write_all(req.as_bytes()).await.unwrap();
                let mut out = Vec::new();
                cli.read_to_end(&mut out).await.unwrap();
                let _ = t.await;
                String::from_utf8_lossy(&out).to_string()
            }
        };
        let ok =
            ask("GET /.well-known/acme-challenge/AbC_d-9 HTTP/1.1\r\nHost: x\r\nCookie: c\r\n\r\n")
                .await;
        assert!(ok.ends_with("key"), "{}", ok);
        let sent = got.lock().unwrap().clone();
        assert!(
            sent.starts_with(
                "GET /.well-known/acme-challenge/AbC_d-9 HTTP/1.1\r\nHost: sub.example.test\r\n"
            ) && !sent.contains("Cookie"),
            "{}",
            sent
        );
        got.lock().unwrap().clear();
        for bad in [
            "GET /sub/kanki-1-123 HTTP/1.1\r\n\r\n",
            "GET /.well-known/acme-challenge/../x HTTP/1.1\r\n\r\n",
            "POST /.well-known/acme-challenge/a HTTP/1.1\r\n\r\n",
            "GET /.well-known/acme-challenge/ HTTP/1.1\r\n\r\n",
        ] {
            assert!(ask(bad).await.starts_with("HTTP/1.1 404"), "{}", bad);
        }
        assert!(
            got.lock().unwrap().is_empty(),
            "nothing else reached the panel"
        );
    }

    #[test]
    fn the_server_name_is_read_from_a_real_client_hello() {
        let (_, cert) = server_tls();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert).unwrap();
        let cfg = rustls::ClientConfig::builder_with_provider(crate::util::tls_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let mut c = rustls::ClientConnection::new(
            Arc::new(cfg),
            rustls::pki_types::ServerName::try_from(NAME).unwrap(),
        )
        .unwrap();
        let mut hello = Vec::new();
        c.write_tls(&mut hello).unwrap();
        use crate::sni::{client_hello_sni, Hello};
        assert!(matches!(client_hello_sni(&hello), Hello::Name(n) if n == NAME));
        assert!(matches!(client_hello_sni(&hello[..20]), Hello::More));
        assert!(matches!(
            client_hello_sni(b"GET / HTTP/1.1\r\n"),
            Hello::Bad
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn the_panel_dials_the_subscription_domain_not_the_server_address() {
        let s = SubIran {
            server: "ir2".into(),
            domain: "s1s.example.shop".into(),
            port: 2053,
            tunnel_port: 8447,
            token: "t".into(),
            ready: true,
            tunnel_id: String::new(),
        };
        let w = want(&s, "127.0.0.1", 8080).unwrap();
        // the Iran server listens, the panel dials it by the subscription domain
        assert_eq!(w["entry"], "ir2");
        assert_eq!(w["exit"], crate::tunnelapi::PANEL_AGENT);
        assert_eq!(w["mode"], "reverse");
        assert_eq!(w["dial"], "s1s.example.shop");
        assert_eq!(w["port"], 8447);
        // its two ports reach the panel's web and TLS listeners and listen on the Iran server's loopback only
        assert_eq!(w["bind"], "127.0.0.1");
        assert_eq!(w["tcp"], json!(["10855:8080", "10856:10857"]));
        // the controller's copy of the same tunnel needs no change; another port or an open bind does
        let mut t = crate::tunnelapi::Tunnel {
            id: "x1".into(),
            name: TUNNEL_NAME.into(),
            entry: "ir2".into(),
            exit: "local".into(),
            kind: "link".into(),
            mode: "reverse".into(),
            transport: "tcp".into(),
            port: 8447,
            conns: 4,
            tcp: vec!["10855:8080".into(), "10856:10857".into()],
            target: "127.0.0.1".into(),
            dial: "s1s.example.shop".into(),
            bind: "127.0.0.1".into(),
            enabled: true,
            ..Default::default()
        };
        assert!(same(&t, &w));
        t.bind = String::new();
        assert!(!same(&t, &w));
        t.bind = "127.0.0.1".into();
        t.port = 8448;
        assert!(!same(&t, &w));
        // off: no tunnel at all
        assert!(want(&SubIran::default(), "127.0.0.1", 8080).is_none());
    }

    #[test]
    fn only_subscription_paths_pass() {
        for p in [
            "/sub/abc",
            "/sub/abc/raw",
            "/sub/abc/json",
            "/api/config/3/wg?sub=x&node=local",
            "/assets/font.woff2",
        ] {
            assert!(allowed_path(p), "{}", p);
        }
        for p in [
            "/",
            "/admin",
            "/api/users",
            "/sub",
            "/assets/../api/users",
            "/sub/%2e%2e/api/users",
            "//sub/x",
            "http://x/sub/a",
            "/sub/a\\..\\b",
        ] {
            assert!(!allowed_path(p), "{}", p);
        }
        // the bot admins' API and the panel's own script never pass; the mini app's own API does
        for p in [
            "/tg/api/admin/whoami",
            "/tg/api/admin/panel?x=1",
            "/tg/api/admin",
            "/assets/panel/js/01.js",
            "/assets/panel",
        ] {
            assert!(!allowed_path(p), "{}", p);
        }
        for p in [
            "/tg/",
            "/tg/api/me",
            "/tg/api/buy",
            "/assets/app.css",
            "/api/app/catalog",
        ] {
            assert!(allowed_path(p), "{}", p);
        }
        // only the four public downloads, exactly: never an agent's files or a longer name
        for p in crate::subdomain::PUBLIC_DL {
            assert!(allowed_path(p), "{}", p);
            assert!(allowed_path(&format!("{}?v=1", p)), "{}", p);
            assert!(
                !allowed_path(&format!("{}/x", p)) && !allowed_path(&format!("{}x", p)),
                "{}",
                p
            );
        }
        for p in ["/dl/kanki-agent", "/dl/", "/dl/v2rayn-win.exe"] {
            assert!(!allowed_path(p), "{}", p);
        }
    }

    #[test]
    fn posts_reach_only_the_app_and_mini_app_apis_with_one_small_body() {
        let post = |path: &str, extra: &str| {
            proxy_head(
                &format!("POST {} HTTP/1.1\r\nHost: x\r\n{}\r\n", path, extra),
                "5.6.7.8",
                "",
            )
        };
        assert_eq!(
            post("/tg/api/buy", "Content-Length: 20\r\n").map(|x| x.1),
            Some(20)
        );
        assert_eq!(
            post("/api/app/trial", "Content-Length: 0\r\n").map(|x| x.1),
            Some(0)
        );
        // never the admins' API, a public path that takes no body, or a body over the bound
        assert!(post("/tg/api/admin/panel", "Content-Length: 2\r\n").is_none());
        assert!(post("/sub/abc", "Content-Length: 2\r\n").is_none());
        assert!(post(
            "/tg/api/buy",
            &format!("Content-Length: {}\r\n", APP_BODY_MAX + 1)
        )
        .is_none());
        assert!(post("/tg/api/buy", "Transfer-Encoding: chunked\r\n").is_none());
        // a second length, also after a first of 0, would smuggle a request behind this one
        assert!(post("/tg/api/buy", "Content-Length: 0\r\nContent-Length: 40\r\n").is_none());
        assert!(post(
            "/api/app/trial",
            "Content-Length: 5\r\nContent-Length: 5\r\n"
        )
        .is_none());
    }

    #[test]
    fn head_is_rewritten_for_the_panel() {
        // a header hidden behind a bare line feed is refused (it would get past the filter)
        assert!(proxy_head(
            "GET /sub/abc HTTP/1.1\r\nUser-Agent: x\nX-Forwarded-For: 127.0.0.1\r\n\r\n",
            "5.6.7.8",
            ""
        )
        .is_none());
        assert!(proxy_head(
            "GET /sub/abc HTTP/1.1\r\nUser-Agent: x\rX-Forwarded-For: 127.0.0.1\r\n\r\n",
            "5.6.7.8",
            ""
        )
        .is_none());
        let h = "GET /sub/abc HTTP/1.1\r\nHost: sub.example.com:2053\r\nConnection: keep-alive\r\nX-Forwarded-For: 6.6.6.6\r\nUser-Agent: v2rayNG\r\n\r\n";
        let (out, _) = proxy_head(h, "5.6.7.8", "").unwrap();
        assert_eq!(out, "GET /sub/abc HTTP/1.1\r\nHost: sub.example.com:2053\r\nUser-Agent: v2rayNG\r\nX-Forwarded-For: 5.6.7.8\r\nX-Forwarded-Proto: https\r\nConnection: close\r\n\r\n");
        assert!(proxy_head("GET /admin HTTP/1.1\r\nHost: x\r\n\r\n", "1.1.1.1", "").is_none());
        assert!(proxy_head("POST /sub/abc HTTP/1.1\r\nHost: x\r\n\r\n", "1.1.1.1", "").is_none());
        // 3.77.1: the app API's POST passes with its small body, never a big or chunked one, never elsewhere
        let (h2, n) = proxy_head("POST /api/app/trial HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: 30\r\n\r\n", "1.1.1.1", "").unwrap();
        assert_eq!(n, 30);
        assert!(
            h2.contains("Content-Length: 30\r\n") && h2.contains("Content-Type: application/json")
        );
        assert!(proxy_head(
            "POST /api/app/trial HTTP/1.1\r\nContent-Length: 5000\r\n\r\n",
            "1.1.1.1",
            ""
        )
        .is_none());
        assert!(proxy_head(
            "POST /api/app/trial HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
            "1.1.1.1",
            ""
        )
        .is_none());
        assert!(proxy_head(
            "POST /api/app/trial HTTP/1.1\r\nContent-Length: 5\r\nContent-Length: 9\r\n\r\n",
            "1.1.1.1",
            ""
        )
        .is_none());
        assert!(proxy_head(
            "POST /api/users HTTP/1.1\r\nContent-Length: 5\r\n\r\n",
            "1.1.1.1",
            ""
        )
        .is_none());
        assert_eq!(
            proxy_head("GET /api/app/catalog HTTP/1.1\r\n\r\n", "1.1.1.1", "").map(|x| x.1),
            Some(0)
        );
        assert!(proxy_head("GET /app/return?t=x HTTP/1.1\r\n\r\n", "1.1.1.1", "").is_none());
        assert!(proxy_head("GET /sub/abc HTTP/2\r\n\r\n", "1.1.1.1", "").is_none());
        assert!(proxy_head(
            "GET /sub/abc HTTP/1.1\r\nHost: x\r\n folded\r\n\r\n",
            "1.1.1.1",
            ""
        )
        .is_none());
    }

    /// The Kanki app through the relay: GET /sub/me with the code in X-Kanki-Sub and a sealed answer asked for
    /// (X-Kanki-Device + X-Kanki-Seal), and a config download with Authorization: Bearer, reach the real panel
    /// router unchanged and come back 200 (sealed with the code and device the app sent)
    #[tokio::test]
    async fn the_app_headers_pass_the_relay() {
        let app = crate::test_app();
        let u = app
            .db
            .create_user("relayuser", 0.0, 0, 1, "wg", "", "", 0)
            .unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up = l.local_addr().unwrap().to_string();
        let router = crate::api::master_router(app.clone());
        tokio::spawn(async move {
            let _ = axum::serve(
                l,
                router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await;
        });
        save(
            &app,
            &SubIran {
                token: "relay-tunnel-token-0123456789".into(),
                ..Default::default()
            },
        );
        let key = relay_key(&settings(&app));
        let ask = |head: String| {
            let (up, key) = (up.clone(), key.clone());
            async move {
                let (mut cli, srv) = tokio::io::duplex(4 << 20);
                let t =
                    tokio::spawn(async move { relay(srv, "203.0.113.7".into(), &up, &key).await });
                cli.write_all(head.as_bytes()).await.unwrap();
                let mut out = Vec::new();
                cli.read_to_end(&mut out).await.unwrap();
                t.await.unwrap().unwrap();
                String::from_utf8_lossy(&out).to_string()
            }
        };
        let code = u.sub_code();
        let dev = "phone-relay-0001";
        let me = ask(format!(
            "GET /sub/me HTTP/1.1\r\nHost: relay.example:2053\r\nUser-Agent: KankiVPN-Android\r\nX-Kanki-Sub: {code}\r\nX-Kanki-Device: {dev}\r\nX-Kanki-Seal: kseal1\r\n\r\n"
        ))
        .await;
        assert!(
            me.starts_with("HTTP/1.1 200"),
            "{}",
            &me[..me.len().min(200)]
        );
        let body = me.split("\r\n\r\n").nth(1).unwrap_or("");
        assert!(
            body.starts_with("kseal1."),
            "the answer is sealed for the app"
        );
        // the bare /sub/<code> path of an older app, and a wrong code (404, not a redirect)
        let old = ask(format!(
            "GET /sub/{code} HTTP/1.1\r\nHost: r\r\nUser-Agent: KankiVPN-Android\r\n\r\n"
        ))
        .await;
        assert!(old.starts_with("HTTP/1.1 200"));
        let miss = ask(
            "GET /sub/me HTTP/1.1\r\nHost: r\r\nX-Kanki-Sub: kanki-1-wrongwrong\r\n\r\n".into(),
        )
        .await;
        assert!(
            miss.starts_with("HTTP/1.1 404"),
            "{}",
            &miss[..miss.len().min(80)]
        );
        // admin paths never pass
        let admin =
            ask("GET /api/users HTTP/1.1\r\nHost: r\r\nAuthorization: Bearer x\r\n\r\n".into())
                .await;
        assert!(admin.starts_with("HTTP/1.1 404"));
    }

    /// 3.69: the relay's signed client address: taken only for exactly the request it was made for, once, recently,
    /// with this panel's key; the limits then count that client, not the relay
    #[tokio::test]
    async fn the_relay_signs_its_clients_address() {
        use axum::http::{HeaderMap, HeaderValue};
        let app = crate::test_app();
        save(
            &app,
            &SubIran {
                token: "relay-tunnel-token-abcdef012345".into(),
                ..Default::default()
            },
        );
        let key = relay_key(&settings(&app));
        let now = crate::util::now();
        let hm = |client: &str, v: &str| {
            let mut h = HeaderMap::new();
            h.insert("x-forwarded-for", HeaderValue::from_str(client).unwrap());
            h.insert(RELAY_HEADER, HeaderValue::from_str(v).unwrap());
            h
        };
        let v = relay_header(&key, "203.0.113.20", "GET", "/sub/x", now);
        assert_eq!(
            verified_client(&app, &hm("203.0.113.20", &v), "GET", "/sub/x", now).as_deref(),
            Some("203.0.113.20")
        );
        // the same header again (captured): refused
        assert_eq!(
            verified_client(&app, &hm("203.0.113.20", &v), "GET", "/sub/x", now),
            None
        );
        // another address, path or method under a good header: refused
        let v = relay_header(&key, "203.0.113.20", "GET", "/sub/x", now);
        assert_eq!(
            verified_client(&app, &hm("203.0.113.21", &v), "GET", "/sub/x", now),
            None
        );
        assert_eq!(
            verified_client(&app, &hm("203.0.113.20", &v), "GET", "/sub/y", now),
            None
        );
        assert_eq!(
            verified_client(&app, &hm("203.0.113.20", &v), "HEAD", "/sub/x", now),
            None
        );
        // old, another key, junk
        let old = relay_header(&key, "203.0.113.20", "GET", "/sub/x", now - RELAY_SKEW - 5);
        assert_eq!(
            verified_client(&app, &hm("203.0.113.20", &old), "GET", "/sub/x", now),
            None
        );
        let other = relay_header("another-key", "203.0.113.20", "GET", "/sub/x", now);
        assert_eq!(
            verified_client(&app, &hm("203.0.113.20", &other), "GET", "/sub/x", now),
            None
        );
        assert_eq!(
            verified_client(&app, &hm("203.0.113.20", "v1;x;y;z"), "GET", "/sub/x", now),
            None
        );
        // through the whole panel from an address that is not this machine (PANEL_BIND public): a signed relay
        // request counts its client; an unsigned one with a made-up address counts the sender
        use tower::ServiceExt;
        let send = |xff: &str, relay: Option<String>| {
            let mut r = axum::http::Request::get("/sub/me")
                .header("x-kanki-sub", "kanki-1-nosuchcode000")
                .header("x-forwarded-for", xff);
            if let Some(v) = relay {
                r = r.header(RELAY_HEADER, v);
            }
            let mut r = r.body(axum::body::Body::empty()).unwrap();
            r.extensions_mut()
                .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                    [198, 51, 100, 40],
                    5555,
                ))));
            crate::api::master_router(app.clone()).oneshot(r)
        };
        let signed = relay_header(&key, "203.0.113.30", "GET", "/sub/me", crate::util::now());
        assert_eq!(
            send("203.0.113.30", Some(signed)).await.unwrap().status(),
            axum::http::StatusCode::NOT_FOUND
        );
        assert!(
            crate::limit::over("sub_miss", "203.0.113.30", 1, 3600),
            "the relayed client is counted"
        );
        assert_eq!(
            send("203.0.113.31", None).await.unwrap().status(),
            axum::http::StatusCode::NOT_FOUND
        );
        assert!(
            !crate::limit::over("sub_miss", "203.0.113.31", 1, 3600),
            "a made-up address is not believed"
        );
        assert!(
            crate::limit::over("sub_miss", "198.51.100.40", 1, 3600),
            "the sender is counted"
        );
    }

    #[test]
    fn link_base_hides_443() {
        assert_eq!(
            link_base("sub.example.net", 2053),
            "https://sub.example.net:2053"
        );
        assert_eq!(link_base("sub.example.net", 443), "https://sub.example.net");
    }
}
