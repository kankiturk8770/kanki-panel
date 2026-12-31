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

mod pass;
mod relay;
#[cfg(test)]
mod tests;
mod web;

pub use pass::*;
pub use relay::*;
pub use web::*;

type St = State<Arc<App>>;

/// name of the relay's tunnel on the controller
const TUNNEL_NAME: &str = "subiran";

/// local port on the Iran server that reaches the panel's web listener
const LOCAL_PORT: u16 = 10855;

const DEFAULT_PORT: u16 = 2053;

/// the hidden tunnel's port on the Iran server (the next free one is taken)
const TUNNEL_PORT: u16 = 8447;

/// paths that are served (the same as on the separate subscription domain)
/// 3.80: the one-tap client downloads (`clientdl`): their own paths (`clientdl::is_app`), never the
/// agents' /dl/ files
const PUBLIC: &[&str] = &["/sub/", "/api/config/", "/assets/", "/tg/"];

/// Under the public prefixes but never public: the panel's own script
const PRIVATE: &[&str] = &["/assets/panel/"];

/// The only paths a POST may go to: the mini app's own API
const POST_TO: &[&str] = &["/tg/api/"];

/// The largest request body the relay passes on (only the mini app's POSTs have one)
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

const SETTING: &str = "sub_iran";

pub fn settings(app: &App) -> SubIran {
    app.db.json(SETTING)
}

/// `settings` for a caller that must not take settings that cannot be read for «switched off»
pub(crate) fn read(app: &App) -> Result<SubIran, String> {
    Ok(app.db.read_json(SETTING)?.unwrap_or_default())
}

fn save(app: &App, s: &SubIran) {
    app.db.save_json(SETTING, s);
}

/// The link is switched off: what is left are the token and the tunnel (`reconcile_tunnel` deletes it by its id)
fn switched_off(s: SubIran) -> SubIran {
    SubIran {
        token: s.token,
        tunnel_port: s.tunnel_port,
        tunnel_id: s.tunnel_id,
        ..Default::default()
    }
}

/// When the admin was last told that the certificate of the link ends
const CERT_WARNED: &str = "subiran_cert_warned";

/// The link is served from a server `live` does not know: it goes off, with its domain; that server
pub(crate) fn keep_server(app: &App, live: impl Fn(&str) -> bool) -> Option<String> {
    let _g = edit().lock().unwrap_or_else(|e| e.into_inner());
    let s = settings(app);
    if s.server.is_empty() || live(&s.server) {
        return None;
    }
    let gone = s.server.clone();
    save(app, &switched_off(s));
    app.db.del(CERT_WARNED);
    pass::relay_gone().notify_one();
    Some(gone)
}

/// What server `sid` reported about the listener goes with it
pub(crate) fn forget_status(sid: &str) {
    last_status()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(sid);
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
///
/// `cdn`: the panel server's own CDN domain and the port it listens on behind it. Then the Iran server dials the panel
/// through the CDN: a line on which what an Iran server answers abroad gets lost still carries what it opens itself.
fn want(s: &SubIran, host: &str, port: u16, cdn: Option<(&str, u16)>) -> Option<Value> {
    if !on(s) || s.tunnel_port == 0 {
        return None;
    }
    let mut w = json!({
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
    });
    if let Some((domain, cdn_port)) = cdn {
        w["mode"] = json!("direct");
        w["transport"] = json!("wss");
        w["port"] = json!(cdn_port);
        for k in ["dial", "host", "sni"] {
            w[k] = json!(domain);
        }
    }
    Some(w)
}

/// The port behind the panel server's CDN domain: the one the tunnel has already, else the first nobody holds. Not
/// 443: in Cloudflare's «Flexible» mode that one arrives at the server on port 80.
fn cdn_port(now: Option<u16>, taken: impl Fn(u16) -> bool) -> Option<u16> {
    let fits = |p: &u16| *p != 443 && !taken(*p);
    now.filter(|p| crate::cdn::CDN_PORTS.contains(p) && fits(p))
        .or_else(|| crate::cdn::CDN_PORTS.into_iter().find(fits))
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
        && t.host == st("host")
        && t.sni == st("sni")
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
    let snap = crate::tunnelapi::snapshot();
    if snap.at == 0 {
        return Ok(false);
    }
    let cur = (!s.tunnel_id.is_empty())
        .then(|| snap.tunnels.iter().find(|t| t.id == s.tunnel_id))
        .flatten();
    let domain = crate::agents::cdn_of(app, "local");
    let cdn = if domain.is_empty() || !on(&s) {
        None
    } else {
        let holds = crate::ports::book(app);
        let taken = |p: u16| {
            crate::ports::holder(&holds, "local", p, false, |h| {
                !s.tunnel_id.is_empty() && h.id == s.tunnel_id
            })
            .is_some()
        };
        let now = cur.filter(|t| t.mode == "direct").map(|t| t.port);
        let p = cdn_port(now, taken)
            .ok_or("every port a CDN passes is already used on the panel server")?;
        Some((domain.as_str(), p))
    };
    let w = want(&s, &host, port, cdn);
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

/// The listener config for the agent of server `sid` (Null = none there). An Err says nothing about it.
pub fn cfg_for(app: &App, sid: &str) -> Result<Value, String> {
    let s = read(app)?;
    if !on(&s) || s.server != sid {
        return Ok(Value::Null);
    }
    let m = mode(&s);
    Ok(json!(SubCfg {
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
    }))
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
        if let Some(text) = cert_warning(st, crate::util::now(), &app.db.get(CERT_WARNED)) {
            app.db.set(CERT_WARNED, &crate::util::now().to_string());
            tokio::spawn(async move { crate::monitor::notify(&text).await });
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

// ------------------------------------------------------------------ admin API

// ------------------------------------------------------------------ the listener (run by the agent)

const CACHE: &str = "/var/lib/kanki/subsrv.json";

/// marks the listener as a user of its domain's certificate (it reloads a renewed one by itself)
const SSL_USER: &str = "kanki-subsrv";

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

// ------------------------------------------------------------------ the panel's side of the passthrough
