//! The panel side of Xray: inbounds (VLESS / VMess / Trojan / Shadowsocks over TCP, WebSocket, gRPC,
//! HTTPUpgrade, XHTTP or mKCP, with TLS or REALITY), which servers run them, the Xray config each
//! server gets, and the share links in the subscription. The clients of every inbound are the panel's
//! own users who have Xray ticked: Xray has no users of its own.
use super::XrayCfg;
use crate::api::err;
use crate::db::User;
use crate::guard;
use crate::util::{now, pct, rand_token, sha256_hex};
use crate::App;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

type St = State<Arc<App>>;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Inbound {
    pub id: String,
    pub remark: String,
    /// the link's name is `remark` as it is (the short name of the apps), not remark-username
    #[serde(skip)]
    pub plain_name: bool,
    pub enabled: bool,
    /// agent server id, or "local" (the panel server)
    pub server: String,
    /// vless | vmess | trojan | shadowsocks
    pub protocol: String,
    pub port: u16,
    /// tcp | ws | grpc | httpupgrade | xhttp | kcp
    pub network: String,
    /// none | tls | reality
    pub security: String,
    /// ws / httpupgrade / xhttp path, tcp http-header path
    pub path: String,
    /// ws / httpupgrade / xhttp host, tcp http-header host
    pub host: String,
    /// grpc service name
    pub service: String,
    /// xhttp mode: auto | packet-up | stream-up | stream-one
    pub mode: String,
    /// tcp: "http" for the HTTP header camouflage, else none
    pub header: String,
    /// VLESS flow (xtls-rprx-vision on TCP + TLS / REALITY)
    pub flow: String,
    /// shadowsocks method and (2022) server key
    pub ss_method: String,
    pub ss_key: String,
    /// TLS: SNI, ALPN, certificate + key (PEM), client fingerprint
    pub sni: String,
    pub alpn: String,
    pub cert: String,
    pub key: String,
    pub fp: String,
    /// REALITY: target site, names, keys, short ids, spiderX
    pub dest: String,
    pub names: String,
    pub private: String,
    pub public: String,
    pub short_ids: String,
    pub spx: String,
    pub sniffing: bool,
    /// what the share link says (for a CDN in front): address, port, TLS at the CDN, SNI there
    pub link_host: String,
    pub link_port: u16,
    pub link_tls: bool,
    pub link_sni: String,
    /// users also get a copy of this inbound's link through its server's CDN domain (`XServer::cdn`)
    pub cdn: bool,
    /// the explicit CDN address users dial: a domain behind the CDN, or a clean IP of the CDN (then the
    /// CDN's domain comes from Host or the server's CDN domain). "" = the server's own address. When set,
    /// every link, subscription line and client config of this inbound goes through it, never straight
    /// to the server.
    pub cdn_address: String,
    /// 3.85: the port takes connections only from the CDN (the agent drops every other address), and only then
    /// does Xray take the user's address from the CDN's header. Needs `cdn_address` (no link goes straight to
    /// the server); a tunnel that forwards this port from another server stops working.
    pub cdn_only: bool,
    /// only these user ids (empty = every user with Xray)
    pub only: Vec<i64>,
    /// listen address ("" = every address)
    pub listen: String,
    /// the inbound stops when its traffic passes this (GB, 0 = no limit) or at this time (0 = never)
    pub total_gb: f64,
    pub expire: i64,
    /// sniffing: what to look at (empty = http, tls, quic), use it for the destination too (not only
    /// for routing), and only the connection metadata
    pub sniff_dest: Vec<String>,
    pub sniff_override: bool,
    pub sniff_meta: bool,
    /// accept the PROXY protocol (behind nginx / HAProxy)
    pub proxy_protocol: bool,
    /// TLS: lowest version, refuse unknown SNI, or a certificate from files on the server
    pub tls_min: String,
    pub reject_sni: bool,
    pub cert_file: String,
    pub key_file: String,
    /// REALITY: PROXY protocol version to the target, largest clock difference (ms)
    pub xver: u8,
    pub max_time_diff: u64,
    /// REALITY (4.0): the oldest Xray a client may run ("1.8.0"; "" = any)
    pub min_client: String,
    /// 4.0: the listening socket: TCP Fast Open, Multipath TCP, and how long sent data may stay unanswered before the
    /// connection is given up (ms, 0 = the system's own)
    pub tfo: bool,
    pub mptcp: bool,
    pub user_timeout: u32,
    /// WebSocket heartbeat (seconds)
    pub heartbeat: u32,
    /// gRPC: multi mode and authority (in the link)
    pub multi_mode: bool,
    pub authority: String,
    /// XHTTP padding, like 100-1000
    pub x_padding: String,
    /// mKCP tuning
    pub kcp_mtu: u32,
    pub kcp_tti: u32,
    pub kcp_up: u32,
    pub kcp_down: u32,
    pub kcp_cong: bool,
    /// VLESS / Trojan over TCP: where other traffic goes
    pub fallbacks: Vec<Fallback>,
    /// TLS: the certificate of the SNI domain from certbot on the server (Let's Encrypt, renewed by itself)
    pub acme: bool,
    /// TLS only: the client splits its TLS ClientHello (3.65), so a filter that reads the SNI from the
    /// first packet does not see it whole. Links carry `fragment=<FRAGMENT>`, and the full client configs
    /// send the proxy through a freedom outbound that fragments.
    pub fragment: bool,
    /// 4.1: VLESS' own encryption (ML-KEM-768 + X25519 between the user's app and this server): "" = off, or how it
    /// looks on the wire: "native", "xorpub" or "random". Without TLS it is what keeps a CDN or a relay in the middle
    /// from reading; only apps with a recent Xray (26 and later, Kanki's too) can use its links
    pub vless_enc: String,
    pub enc_private: String,
    pub enc_public: String,
}

/// REALITY hands every connection that is not one of our users' on to the target site: that is its disguise, and
/// nothing of it is counted for any user. A visitor (or a filter that looks) gets the site's page at full speed; what
/// keeps pulling data after `after` bytes is slowed down to `rate` bytes a second, so the server is worth nothing as
/// somebody's free relay (4.0; before, a target on a shared CDN carried strangers' whole traffic).
pub const FALLBACK_AFTER: u64 = 1 << 20;
pub const FALLBACK_RATE: u64 = 32 << 10;
pub const FALLBACK_BURST: u64 = 128 << 10;

/// The client-side fragment the links of a `fragment` inbound carry: packets, length, interval (ms)
pub const FRAGMENT: (&str, &str, &str) = ("tlshello", "100-200", "10-20");

/// `fragment=packets,length,interval` of a link, when it has one in a form Xray takes
fn link_fragment(link: &str) -> Option<(String, String, String)> {
    let q = link.split('#').next()?.split_once('?')?.1;
    let v = q.split('&').find_map(|kv| kv.strip_prefix("fragment="))?;
    let v = v.replace("%2C", ",").replace("%2c", ",");
    let mut it = v.split(',');
    let (p, l, i) = (
        it.next()?.to_string(),
        it.next()?.to_string(),
        it.next()?.to_string(),
    );
    let range = |x: &str| {
        let (a, b) = x.split_once('-').unwrap_or((x, x));
        !a.is_empty()
            && !b.is_empty()
            && a.len() <= 5
            && b.len() <= 5
            && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit())
    };
    let packets_ok = p == "tlshello" || range(&p);
    (it.next().is_none() && packets_ok && range(&l) && range(&i)).then_some((p, l, i))
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Fallback {
    pub name: String,
    pub alpn: String,
    pub path: String,
    /// port, addr:port or a unix socket path
    pub dest: String,
    pub xver: u8,
}

/// A routing rule built in the panel: what matches, and the outbound it goes to.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct XRule {
    pub name: String,
    pub off: bool,
    /// lists separated by commas or new lines (geosite:, domain:, regexp:, geoip:, CIDR ...)
    pub domain: String,
    pub ip: String,
    pub port: String,
    /// tcp | udp | tcp,udp | ""
    pub network: String,
    /// http, tls, bittorrent, quic
    pub protocol: String,
    /// inbound ids
    pub inbound: Vec<String>,
    /// panel user ids
    pub users: Vec<i64>,
    /// outbound tag (direct, block or one of ours)
    pub outbound: String,
}

/// An outbound built in the panel.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct XOut {
    pub tag: String,
    /// freedom | blackhole | socks | http | link | json
    pub kind: String,
    pub address: String,
    pub port: u16,
    pub user: String,
    pub pass: String,
    /// kind "link": a vless:// vmess:// trojan:// ss:// link of another server
    pub link: String,
    /// kind "json": the whole outbound
    pub json: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct XServer {
    /// agent server id, or "local"
    pub server: String,
    /// the address users connect to (domain or IP); empty = the address the server reports from
    pub address: String,
    /// `address` is a domain: the server gets its certificate with certbot, and the server's TLS
    /// inbounds with the automatic certificate use it
    pub ssl: bool,
    /// a domain of this server behind a CDN (Cloudflare …), apart from `address`: the inbounds that can
    /// go through a CDN and have `cdn` on give users one more link with it. The main domain stays as it
    /// is, so REALITY and TCP links never go through the CDN.
    pub cdn: String,
}

/// Ports a CDN (Cloudflare) passes on to the server: with TLS, and without.
const CDN_TLS_PORTS: &[u16] = &[443, 2053, 2083, 2087, 2096, 8443];
const CDN_PLAIN_PORTS: &[u16] = &[80, 8080, 8880, 2052, 2082, 2086, 2095];

/// Why this inbound cannot go through a CDN ("" = it can). `cdn` is its server's CDN domain ("" = not
/// checked against it).
pub fn cdn_unfit(ib: &Inbound, cdn: &str) -> &'static str {
    if ib.protocol == "shadowsocks" {
        return "Shadowsocks cannot go through a CDN";
    }
    if ib.security == "reality" {
        return "REALITY cannot go through a CDN";
    }
    if !["ws", "httpupgrade", "xhttp", "grpc"].contains(&ib.network.as_str()) {
        return "only WS, HTTPUpgrade, XHTTP and gRPC go through a CDN";
    }
    let tls = ib.security == "tls";
    if tls && !CDN_TLS_PORTS.contains(&ib.port) {
        return "with TLS the CDN only passes ports 443, 2053, 2083, 2087, 2096 and 8443";
    }
    if !tls && !CDN_PLAIN_PORTS.contains(&ib.port) {
        return "without TLS the CDN only passes ports 80, 8080, 8880, 2052, 2082, 2086 and 2095";
    }
    let h = ib.host.trim();
    if ib.network != "grpc" && !h.is_empty() && (cdn.is_empty() || !h.eq_ignore_ascii_case(cdn)) {
        return "the Host of this inbound must be empty (the CDN sends its own domain)";
    }
    ""
}

/// The CDN domain of a server ("" = none).
pub fn server_cdn(s: &XraySettings, sid: &str) -> String {
    s.servers
        .iter()
        .find(|x| x.server == sid)
        .map(|x| x.cdn.trim().trim_matches('.').to_ascii_lowercase())
        .filter(|d| is_domain(d))
        .unwrap_or_default()
}

/// A domain (not an IP, not empty)?
fn is_domain(d: &str) -> bool {
    let d = d.trim().trim_matches('.');
    d.parse::<std::net::IpAddr>().is_err()
        && d.contains('.')
        && d.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

/// The domain of a server whose certificate the panel keeps ("" = none).
pub fn server_domain(s: &XraySettings, sid: &str) -> String {
    s.servers
        .iter()
        .find(|x| x.server == sid && x.ssl && is_domain(&x.address))
        .map(|x| x.address.trim().trim_matches('.').to_ascii_lowercase())
        .unwrap_or_default()
}

/// The connection policy when the admin set none: handshake, connIdle, uplinkOnly, downlinkOnly (seconds). 4.0: Xray's
/// own values again. The tighter ones of 3.72 (120 / 1 / 1) ended a phone's quiet connections (messages, calls waiting)
/// every two minutes and cut a slow download one second after the app had finished asking; a revoked user needs none of
/// it, `krevoked` blocks them at once.
pub const POLICY_DEFAULT: (u32, u32, u32, u32) = (4, 300, 2, 5);

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct XraySettings {
    pub on: bool,
    /// Xray-core release tag ("" = latest)
    pub version: String,
    pub servers: Vec<XServer>,
    pub inbounds: Vec<Inbound>,
    pub block_private: bool,
    pub block_bt: bool,
    /// advanced: extra routing rules and outbounds (JSON arrays)
    pub rules: String,
    pub outbounds: String,
    pub secret: String,
    /// none | error | warning | info | debug ("" = warning)
    pub log_level: String,
    /// IPIfNonMatch | IPOnDemand ("" and the AsIs of before = IPIfNonMatch: see `server_strategy`)
    pub domain_strategy: String,
    /// Xray's own DNS servers (comma separated, empty = the system's)
    pub dns: String,
    /// resolve and connect over IPv4 only
    pub ipv4: bool,
    pub block_ads: bool,
    /// block Iranian sites and addresses (they must not see the server)
    pub block_ir: bool,
    pub rule_list: Vec<XRule>,
    pub outs: Vec<XOut>,
    /// the outbound everything else goes to ("" = direct)
    pub default_out: String,
    /// write Xray's access log (who opened what): off by default, it grows fast
    pub access_log: bool,
    /// connection policy in seconds (0 = Xray's own default): handshake, idle, after the uplink / downlink closed
    pub handshake: u32,
    pub conn_idle: u32,
    pub uplink_only: u32,
    pub downlink_only: u32,
}

pub fn settings(app: &App) -> XraySettings {
    let s = load(app);
    if !s.secret.is_empty() {
        return s;
    }
    // the first read ever makes the secret, under the lock (two at once made two secrets, one lost)
    edit(app).1
}

fn load(app: &App) -> XraySettings {
    let mut s: XraySettings =
        serde_json::from_str(&app.db.get("xray_cfg")).unwrap_or_else(|_| XraySettings {
            block_private: true,
            block_bt: false,
            ..Default::default()
        });
    // the CDN domain is the server's (4.0): kept with the server, read here; what stands in this setting is a copy
    if app.db.get(CDN_MOVED) == "1" {
        for x in s.servers.iter_mut() {
            x.cdn = crate::agents::cdn_of(app, &x.server);
        }
    }
    s
}

/// The Xray settings are read, changed and written back by many requests: one at a time
fn cfg_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

/// 3.85: the settings to change, with the lock held until the guard goes (two saves at once lost one of them).
/// Never call `edit` again, or anything that does, while holding it.
fn edit(app: &App) -> (std::sync::MutexGuard<'static, ()>, XraySettings) {
    let g = cfg_lock();
    let mut s = load(app);
    if s.secret.is_empty() {
        s.secret = rand_token(40);
        save(app, &s);
    }
    (g, s)
}

/// Set once the CDN domains of the Xray servers were moved to the servers themselves
const CDN_MOVED: &str = "mig_400_cdn";

/// Once (4.0): the CDN domain typed for an Xray server becomes the server's own
pub fn cdn_moves_once(app: &App) {
    if app.db.get(CDN_MOVED) == "1" {
        return;
    }
    for x in load(app)
        .servers
        .iter()
        .filter(|x| !x.cdn.trim().is_empty())
    {
        if crate::agents::cdn_of(app, &x.server).is_empty() {
            crate::agents::set_cdn(app, &x.server, x.cdn.trim());
        }
    }
    app.db.set(CDN_MOVED, "1");
}

fn save(app: &App, s: &XraySettings) {
    app.db
        .set("xray_cfg", &serde_json::to_string(s).unwrap_or_default());
}

/// A deleted user leaves the "only these users" lists of the inbounds. Its number goes to the next new
/// user, who must not get inbounds that were limited to the old one. A list that becomes empty would mean
/// "every user", so it keeps 0 (no user has that number): still nobody.
pub fn forget_user(app: &App, id: i64) {
    let (_cfg, mut s) = edit(app);
    let mut changed = false;
    for ib in s.inbounds.iter_mut().filter(|ib| ib.only.contains(&id)) {
        ib.only.retain(|x| *x != id);
        if ib.only.is_empty() {
            ib.only.push(0);
        }
        changed = true;
    }
    if changed {
        save(app, &s);
    }
}

// ------------------------------------------------------------------ per-user credentials

/// A stable UUID for a subscription code (changes when the user's link is renewed).
pub fn user_uuid(code: &str) -> String {
    let h = sha256_hex(&format!("kanki-xray|{}", code));
    let mut b: Vec<char> = h[..32].chars().collect();
    b[12] = '4';
    b[16] = ['8', '9', 'a', 'b'][(b[16].to_digit(16).unwrap_or(0) % 4) as usize];
    let s: String = b.into_iter().collect();
    format!(
        "{}-{}-{}-{}-{}",
        &s[..8],
        &s[8..12],
        &s[12..16],
        &s[16..20],
        &s[20..32]
    )
}

/// The Trojan / Shadowsocks password of an account from before 3.69 (`creds::xray_pass` picks)
pub(crate) fn user_pass(code: &str) -> String {
    sha256_hex(&format!("kanki-pass|{}", code))[..24].to_string()
}

fn ss_key_len(method: &str) -> usize {
    if method == "2022-blake3-aes-128-gcm" {
        16
    } else {
        32
    }
}

fn is_2022(method: &str) -> bool {
    method.starts_with("2022-")
}

fn b64_std(b: &[u8]) -> String {
    crate::util::b64(b)
}

fn b64_url(b: &[u8]) -> String {
    crate::util::b64(b)
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_string()
}

/// The Shadowsocks 2022 key bytes of an account from before 3.69 (`creds::ss_bytes` picks)
pub(crate) fn ss_legacy_bytes(code: &str) -> Vec<u8> {
    hex::decode(sha256_hex(&format!("kanki-ss|{}", code))).unwrap_or_default()
}

fn ss_user_key(u: &User, method: &str) -> String {
    let h = crate::creds::ss_bytes(u);
    b64_std(&h[..ss_key_len(method).min(h.len())])
}

/// A REALITY key pair: (private, public), base64url without padding like `xray x25519`.
pub fn reality_keys() -> (String, String) {
    let mut k: [u8; 32] = rand::random();
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;
    let p = x25519_dalek::x25519(k, x25519_dalek::X25519_BASEPOINT_BYTES);
    (b64_url(&k), b64_url(&p))
}

fn list(s: &str) -> Vec<String> {
    s.split(|c: char| c == ',' || c.is_whitespace())
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

// ------------------------------------------------------------------ the Xray config of a server

fn xray_users(app: &App) -> Vec<User> {
    app.db
        .users()
        .into_iter()
        .filter(|u| u.active() && u.has_proto("xray"))
        .collect()
}

/// Does user `u` get Xray server `sid`: their own list of servers names it, or they have none and it takes their tier.
/// 4.0: before, the list was read for WireGuard, AmneziaWG and Hysteria2 only, and Xray went to everyone
fn on_server(node: Option<&crate::db::Node>, u: &User) -> bool {
    node.is_none_or(|n| u.takes_server(n))
}

/// The VPN node next to Xray server `sid` (its row carries who the server is for)
fn node_beside(app: &App, sid: &str) -> Option<crate::db::Node> {
    if sid == "local" {
        return app.db.node("local");
    }
    let node = crate::agents::servers(app)
        .into_iter()
        .find(|s| s.id == sid)?
        .node;
    app.db.node(&node)
}

/// Xray's users on server `sid`
fn users_on(app: &App, sid: &str) -> Vec<User> {
    let node = node_beside(app, sid);
    xray_users(app)
        .into_iter()
        .filter(|u| on_server(node.as_ref(), u))
        .collect()
}

/// Once (4.0): an account with its own list of servers had Xray everywhere, whatever the list said. The servers that
/// run Xray now are added to those lists, so nobody loses a config they use
pub fn lists_follow_once(app: &App) {
    const DONE: &str = "mig_400_xray_lists";
    if app.db.get(DONE) == "1" {
        return;
    }
    let nodes: Vec<String> = settings(app)
        .servers
        .iter()
        .filter_map(|x| node_beside(app, &x.server))
        .map(|n| n.id)
        .collect();
    for u in app
        .db
        .users()
        .into_iter()
        .filter(|u| u.explicit_nodes() && u.has_proto("xray"))
    {
        let mut l: Vec<&str> = u
            .nodes
            .split(',')
            .map(|x| x.trim())
            .filter(|x| !x.is_empty())
            .collect();
        let had = l.len();
        for n in &nodes {
            if !l.contains(&n.as_str()) {
                l.push(n);
            }
        }
        if l.len() == had {
            continue;
        }
        if let Err(e) = app.db.exec(
            "UPDATE users SET nodes=?1 WHERE id=?2",
            &[&l.join(","), &u.id],
        ) {
            eprintln!("xray: the server list of user {}: {}", u.id, e);
            return;
        }
    }
    app.db.set(DONE, "1");
}

fn clients(ib: &Inbound, users: &[User]) -> Vec<Value> {
    users
        .iter()
        .filter(|u| ib.only.is_empty() || ib.only.contains(&u.id))
        .map(|u| {
            let email = format!("u{}", u.id);
            match ib.protocol.as_str() {
                "vless" => {
                    let mut c = json!({ "id": crate::creds::xray_uuid(u), "email": email });
                    if !ib.flow.is_empty() && ib.network == "tcp" && ib.security != "none" {
                        c["flow"] = json!(ib.flow);
                    }
                    c
                }
                "vmess" => json!({ "id": crate::creds::xray_uuid(u), "email": email }),
                "trojan" => json!({ "password": crate::creds::xray_pass(u), "email": email }),
                _ => {
                    if is_2022(&ib.ss_method) {
                        json!({ "password": ss_user_key(u, &ib.ss_method), "email": email })
                    } else {
                        json!({ "method": ib.ss_method, "password": crate::creds::xray_pass(u), "email": email })
                    }
                }
            }
        })
        .collect()
}

fn pem_lines(p: &str) -> Vec<String> {
    p.lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

fn stream(ib: &Inbound) -> Value {
    let mut st =
        json!({ "network": if ib.network.is_empty() { "tcp" } else { ib.network.as_str() } });
    let path = if ib.path.is_empty() {
        "/".to_string()
    } else {
        ib.path.clone()
    };
    match ib.network.as_str() {
        "ws" => {
            st["wsSettings"] = json!({ "path": path, "host": ib.host });
            if ib.heartbeat > 0 {
                st["wsSettings"]["heartbeatPeriod"] = json!(ib.heartbeat);
            }
        }
        "httpupgrade" => st["httpupgradeSettings"] = json!({ "path": path, "host": ib.host }),
        "xhttp" => {
            st["xhttpSettings"] = json!({ "path": path, "host": ib.host, "mode": if ib.mode.is_empty() { "auto" } else { ib.mode.as_str() } });
            if !ib.x_padding.trim().is_empty() {
                st["xhttpSettings"]["xPaddingBytes"] = json!(ib.x_padding.trim());
            }
        }
        "grpc" => st["grpcSettings"] = json!({ "serviceName": ib.service }),
        // Xray 26 removed the mKCP seed and header (now "finalmask"): plain mKCP
        "kcp" => {
            let mut k = json!({});
            // mtu: the whole datagram stays under the mobile network's 1380 (+ IPv4 20 + UDP 8)
            for (name, v) in [
                ("mtu", ib.kcp_mtu.min(1352)),
                ("tti", ib.kcp_tti),
                ("uplinkCapacity", ib.kcp_up),
                ("downlinkCapacity", ib.kcp_down),
            ] {
                if v > 0 {
                    k[name] = json!(v);
                }
            }
            if ib.kcp_cong {
                k["congestion"] = json!(true);
            }
            st["kcpSettings"] = k;
        }
        _ => {
            if ib.header == "http" {
                st["tcpSettings"] = json!({ "header": { "type": "http", "request": { "path": [path], "headers": { "Host": list(&ib.host) } } } });
            }
        }
    }
    match ib.security.as_str() {
        "tls" => {
            st["security"] = json!("tls");
            let cert = if ib.acme {
                let (c, k) = crate::certbot::files(ib.sni.trim());
                json!({ "certificateFile": c, "keyFile": k })
            } else if !ib.cert_file.trim().is_empty() {
                json!({ "certificateFile": ib.cert_file.trim(), "keyFile": ib.key_file.trim() })
            } else {
                json!({ "certificate": pem_lines(&ib.cert), "key": pem_lines(&ib.key) })
            };
            st["tlsSettings"] = json!({
                "serverName": ib.sni,
                "alpn": server_alpn(ib),
                "certificates": [cert],
            });
            if !ib.tls_min.is_empty() {
                st["tlsSettings"]["minVersion"] = json!(ib.tls_min);
            }
            if ib.reject_sni {
                st["tlsSettings"]["rejectUnknownSni"] = json!(true);
            }
        }
        "reality" => {
            st["security"] = json!("reality");
            st["realitySettings"] = json!({
                "show": false, "dest": ib.dest, "xver": ib.xver, "serverNames": list(&ib.names),
                "privateKey": ib.private, "shortIds": list(&ib.short_ids),
            });
            for k in ["limitFallbackUpload", "limitFallbackDownload"] {
                st["realitySettings"][k] = json!({ "afterBytes": FALLBACK_AFTER, "bytesPerSec": FALLBACK_RATE, "burstBytesPerSec": FALLBACK_BURST });
            }
            if ib.max_time_diff > 0 {
                st["realitySettings"]["maxTimeDiff"] = json!(ib.max_time_diff);
            }
            if !ib.min_client.is_empty() {
                st["realitySettings"]["minClientVer"] = json!(ib.min_client);
            }
        }
        _ => {}
    }
    let mut sock = serde_json::Map::new();
    if ib.network != "kcp" {
        for (k, on) in [
            ("acceptProxyProtocol", ib.proxy_protocol),
            ("tcpFastOpen", ib.tfo),
            ("tcpMptcp", ib.mptcp),
        ] {
            if on {
                sock.insert(k.into(), json!(true));
            }
        }
        if ib.user_timeout > 0 {
            sock.insert("tcpUserTimeout".into(), json!(ib.user_timeout));
        }
    }
    if !sock.is_empty() {
        st["sockopt"] = Value::Object(sock);
    }
    // through a CDN the address Xray sees is the CDN's, shared by many users: the connection limit (which
    // counts devices by address) would count edges, not phones. Behind Cloudflare its header carries the
    // user's address. 3.85: anyone who reaches the port directly could write that header too, so it is
    // trusted only on a CDN-only inbound, whose port the agent opens to the CDN alone (`cdn_ports`).
    if cdn_trusted(ib) {
        if !st["sockopt"].is_object() {
            st["sockopt"] = json!({});
        }
        st["sockopt"]["trustedXForwardedFor"] = json!(["CF-Connecting-IP"]);
    }
    st
}

/// The ALPN a TLS inbound answers with. WebSocket and HTTPUpgrade start as an HTTP/1.1 request: a server that also
/// offers h2 gets it picked by every browser-like client, and the upgrade then fails
fn server_alpn(ib: &Inbound) -> Vec<String> {
    if matches!(ib.network.as_str(), "ws" | "httpupgrade") {
        vec!["http/1.1".into()]
    } else if ib.alpn.is_empty() {
        vec!["h2".into(), "http/1.1".into()]
    } else {
        list(&ib.alpn)
    }
}

fn fallbacks_json(ib: &Inbound) -> Vec<Value> {
    ib.fallbacks
        .iter()
        .filter(|f| !f.dest.trim().is_empty())
        .map(|f| {
            let d = f.dest.trim();
            let mut v = json!({ "dest": d.parse::<u16>().map(|p| json!(p)).unwrap_or(json!(d)) });
            if !f.name.trim().is_empty() {
                v["name"] = json!(f.name.trim());
            }
            if !f.alpn.trim().is_empty() {
                v["alpn"] = json!(f.alpn.trim());
            }
            if !f.path.trim().is_empty() {
                v["path"] = json!(f.path.trim());
            }
            if f.xver > 0 {
                v["xver"] = json!(f.xver);
            }
            v
        })
        .collect()
}

/// How long a client may resume its session without a new handshake, as Xray writes it
const ENC_RESUME: &str = "600s";
/// The looks of VLESS' encryption on the wire
const ENC_MODES: &[&str] = &["native", "xorpub", "random"];

/// The server's `decryption` and the links' `encryption` value of a VLESS inbound ("none" without it)
fn vless_enc(ib: &Inbound) -> (String, String) {
    if ib.vless_enc.is_empty() || ib.enc_private.is_empty() || ib.enc_public.is_empty() {
        return ("none".into(), "none".into());
    }
    let of =
        |time: &str, key: &str| format!("mlkem768x25519plus.{}.{}.{}", ib.vless_enc, time, key);
    (of(ENC_RESUME, &ib.enc_private), of("0rtt", &ib.enc_public))
}

fn inbound_json(ib: &Inbound, users: &[User]) -> Value {
    let cl = clients(ib, users);
    let mut settings = match ib.protocol.as_str() {
        "vless" => json!({ "clients": cl, "decryption": vless_enc(ib).0 }),
        "shadowsocks" if is_2022(&ib.ss_method) => {
            json!({ "method": ib.ss_method, "password": ib.ss_key, "clients": cl, "network": "tcp,udp" })
        }
        "shadowsocks" => json!({ "clients": cl, "network": "tcp,udp" }),
        _ => json!({ "clients": cl }),
    };
    let fb = fallbacks_json(ib);
    if !fb.is_empty()
        && (ib.protocol == "vless" || ib.protocol == "trojan")
        && ib.network == "tcp"
        && ib.security != "reality"
    {
        settings["fallbacks"] = json!(fb);
    }
    let listen = if ib.listen.trim().is_empty() {
        "0.0.0.0"
    } else {
        ib.listen.trim()
    };
    let mut v = json!({ "tag": format!("in-{}", ib.id), "listen": listen, "port": ib.port, "protocol": ib.protocol, "settings": settings, "streamSettings": stream(ib) });
    if ib.sniffing {
        let dest: Vec<String> = if ib.sniff_dest.is_empty() {
            vec!["http".into(), "tls".into(), "quic".into()]
        } else {
            ib.sniff_dest.clone()
        };
        v["sniffing"] =
            json!({ "enabled": true, "destOverride": dest, "routeOnly": !ib.sniff_override });
        if ib.sniff_meta {
            v["sniffing"]["metadataOnly"] = json!(true);
        }
    }
    v
}

/// 3.85: also the unspecified IPv6 address and NAT64 (a way to an IPv4 address the IPv4 rules block).
/// 3.85.1: never `::ffff:0:0/96`: Xray (Go) reads an IPv4-mapped network as IPv4, so it either refuses the config
/// or blocks every IPv4 address; a mapped address is matched as the IPv4 address it is, so the IPv4 rules cover it.
const PRIVATE_NETS: &[&str] = &[
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "fc00::/7",
    "fe80::/10",
    "::1/128",
    "::/128",
    "64:ff9b::/96",
];

/// The server's routing strategy. 3.85: never AsIs: with it a domain that resolves to a private or loopback
/// address is never matched against the IP rules, so it gets past them; IPIfNonMatch resolves every domain no
/// domain rule caught and checks the IP rules too.
fn server_strategy(set: &str) -> &str {
    match set {
        "IPOnDemand" => "IPOnDemand",
        _ => "IPIfNonMatch",
    }
}

/// The outbound of a panel-built outbound (None when it cannot be built).
pub fn out_json(o: &XOut, ipv4: bool) -> Result<Value, String> {
    let tag = o.tag.trim();
    let mut v = match o.kind.as_str() {
        "blackhole" => json!({ "protocol": "blackhole" }),
        "socks" | "http" => {
            if o.address.trim().is_empty() || o.port == 0 {
                return Err(format!("{}: address and port are required", tag));
            }
            let mut srv = json!({ "address": o.address.trim(), "port": o.port });
            if !o.user.is_empty() {
                srv["users"] = json!([{ "user": o.user, "pass": o.pass }]);
            }
            json!({ "protocol": o.kind, "settings": { "servers": [srv] } })
        }
        "link" => link_outbound(o.link.trim())?,
        "json" => match serde_json::from_str::<Value>(&o.json) {
            Ok(Value::Object(m)) => Value::Object(m),
            _ => return Err(format!("{}: the outbound is not a JSON object", tag)),
        },
        _ => {
            json!({ "protocol": "freedom", "settings": if ipv4 { json!({ "domainStrategy": "UseIPv4" }) } else { json!({}) } })
        }
    };
    v["tag"] = json!(tag);
    Ok(v)
}

fn csv(s: &str) -> Vec<String> {
    s.split([',', '\n'])
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

fn rule_json(r: &XRule, tags: &[String]) -> Option<Value> {
    let mut v = json!({ "type": "field" });
    let mut any = false;
    for (k, val) in [
        ("domain", csv(&r.domain)),
        ("ip", csv(&r.ip)),
        ("protocol", csv(&r.protocol)),
    ] {
        if !val.is_empty() {
            v[k] = json!(val);
            any = true;
        }
    }
    if !r.port.trim().is_empty() {
        v["port"] = json!(r.port.trim().replace(' ', ""));
        any = true;
    }
    if !r.network.trim().is_empty() {
        v["network"] = json!(r.network.trim());
        any = true;
    }
    if !r.inbound.is_empty() {
        v["inboundTag"] = json!(r
            .inbound
            .iter()
            .map(|i| format!("in-{}", i))
            .collect::<Vec<_>>());
        any = true;
    }
    if !r.users.is_empty() {
        v["user"] = json!(r
            .users
            .iter()
            .map(|i| format!("u{}", i))
            .collect::<Vec<_>>());
        any = true;
    }
    let out = if r.outbound.is_empty() {
        "direct".to_string()
    } else {
        r.outbound.clone()
    };
    if !any || r.off || !tags.contains(&out) {
        return None;
    }
    v["outboundTag"] = json!(out);
    Some(v)
}

pub fn build_config(s: &XraySettings, sid: &str, users: &[User]) -> Value {
    let inbounds: Vec<Value> = s
        .inbounds
        .iter()
        .filter(|ib| ib.enabled && ib.server == sid)
        .map(|ib| inbound_json(ib, users))
        .collect();
    let mut outbounds = vec![
        json!({ "protocol": "freedom", "tag": "direct", "settings": if s.ipv4 { json!({ "domainStrategy": "UseIPv4" }) } else { json!({}) } }),
        json!({ "protocol": "blackhole", "tag": "block" }),
    ];
    for o in &s.outs {
        if let Ok(v) = out_json(o, s.ipv4) {
            outbounds.push(v);
        }
    }
    if let Ok(Value::Array(extra)) = serde_json::from_str::<Value>(&s.outbounds) {
        // a custom outbound first becomes the default route
        let mut e = extra;
        e.extend(outbounds);
        outbounds = e;
    }
    // the chosen default goes first (Xray sends what no rule catches to the first outbound)
    if !s.default_out.is_empty() {
        if let Some(i) = outbounds
            .iter()
            .position(|o| o["tag"].as_str() == Some(s.default_out.as_str()))
        {
            let d = outbounds.remove(i);
            outbounds.insert(0, d);
        }
    }
    let tags: Vec<String> = outbounds
        .iter()
        .filter_map(|o| o["tag"].as_str().map(|t| t.to_string()))
        .collect();
    let mut rules = vec![json!({ "type": "field", "inboundTag": ["api"], "outboundTag": "api" })];
    // the server's own loopback, always (also with «block private networks» off): Xray's control API
    // (127.0.0.1:10085, no password), the panel and the other local services listen there
    rules
        .push(json!({ "type": "field", "ip": ["127.0.0.0/8", "::1/128"], "outboundTag": "block" }));
    rules.push(json!({ "type": "field", "domain": ["full:localhost", "domain:localhost"], "outboundTag": "block" }));
    // 3.68: private and link-local networks (the provider's other machines, cloud metadata at 169.254.169.254)
    // are always blocked for users, whatever «block private networks» says (it is kept for old settings files)
    rules.push(json!({ "type": "field", "ip": PRIVATE_NETS, "outboundTag": "block" }));
    if s.block_bt {
        rules.push(json!({ "type": "field", "protocol": ["bittorrent"], "outboundTag": "block" }));
    }
    if s.block_ads {
        rules.push(json!({ "type": "field", "domain": ["geosite:category-ads-all"], "outboundTag": "block" }));
    }
    if s.block_ir {
        rules.push(json!({ "type": "field", "domain": ["domain:ir", "geosite:category-ir"], "outboundTag": "block" }));
        rules.push(json!({ "type": "field", "ip": ["geoip:ir"], "outboundTag": "block" }));
    }
    rules.extend(s.rule_list.iter().filter_map(|r| rule_json(r, &tags)));
    if let Ok(Value::Array(extra)) = serde_json::from_str::<Value>(&s.rules) {
        rules.extend(extra);
    }
    let level = if s.log_level.is_empty() {
        "warning"
    } else {
        s.log_level.as_str()
    };
    let strategy = server_strategy(&s.domain_strategy);
    let mut cfg = json!({
        "log": if s.access_log { json!({ "loglevel": level }) } else { json!({ "loglevel": level, "access": "none" }) },
        "api": { "tag": "api", "listen": format!("127.0.0.1:{}", super::API_PORT), "services": ["HandlerService", "StatsService", "RoutingService"] },
        "stats": {},
        "policy": {
            "levels": { "0": { "statsUserUplink": true, "statsUserDownlink": true, "statsUserOnline": true } },
            "system": { "statsInboundUplink": true, "statsInboundDownlink": true },
        },
        "inbounds": inbounds,
        "outbounds": outbounds,
        "routing": { "domainStrategy": strategy, "rules": rules },
    });
    for (k, v, d) in [
        ("handshake", s.handshake, POLICY_DEFAULT.0),
        ("connIdle", s.conn_idle, POLICY_DEFAULT.1),
        ("uplinkOnly", s.uplink_only, POLICY_DEFAULT.2),
        ("downlinkOnly", s.downlink_only, POLICY_DEFAULT.3),
    ] {
        cfg["policy"]["levels"]["0"][k] = json!(if v > 0 { v } else { d });
    }
    let dns = csv(&s.dns);
    if !dns.is_empty() {
        cfg["dns"] =
            json!({ "servers": dns, "queryStrategy": if s.ipv4 { "UseIPv4" } else { "UseIP" } });
    }
    cfg
}

// ------------------------------------------------------------------ an outbound from a share link

fn query_map(q: &str) -> HashMap<String, String> {
    q.split('&')
        .filter_map(|kv| {
            let mut it = kv.splitn(2, '=');
            let k = it.next()?.to_string();
            Some((k, crate::util::pct_decode(it.next().unwrap_or(""))))
        })
        .collect()
}

fn b64_any(s: &str) -> Option<Vec<u8>> {
    let t = s.trim().replace('-', "+").replace('_', "/");
    let pad = (4 - t.len() % 4) % 4;
    crate::util::b64decode(&format!("{}{}", t, "=".repeat(pad)))
}

fn split_host_port(hp: &str) -> Option<(String, u16)> {
    let (h, p) = if let Some(rest) = hp.strip_prefix('[') {
        let i = rest.find(']')?;
        (rest[..i].to_string(), rest[i + 1..].strip_prefix(':')?)
    } else {
        let i = hp.rfind(':')?;
        (hp[..i].to_string(), &hp[i + 1..])
    };
    Some((h, p.parse().ok()?))
}

/// The stream settings a client uses for a link's transport and security.
fn client_stream(q: &HashMap<String, String>) -> Result<Value, String> {
    let g = |k: &str| q.get(k).cloned().unwrap_or_default();
    let net = {
        let n = g("type");
        if n.is_empty() {
            "tcp".to_string()
        } else {
            n
        }
    };
    // 3.85: a transport or security Xray would refuse is refused here, with the reason (the config failed later)
    if ![
        "tcp",
        "raw",
        "ws",
        "httpupgrade",
        "xhttp",
        "splithttp",
        "grpc",
        "kcp",
    ]
    .contains(&net.as_str())
    {
        return Err(format!(
            "the link's transport «{}» is not supported",
            net.chars().take(20).collect::<String>()
        ));
    }
    if !["", "none", "tls", "reality"].contains(&g("security").as_str()) {
        return Err("the link's security is not none, tls or reality".into());
    }
    let mut st = json!({ "network": net });
    let path = {
        let p = g("path");
        if p.is_empty() {
            "/".to_string()
        } else {
            p
        }
    };
    match net.as_str() {
        "ws" => st["wsSettings"] = json!({ "path": path, "host": g("host") }),
        "httpupgrade" => st["httpupgradeSettings"] = json!({ "path": path, "host": g("host") }),
        "xhttp" | "splithttp" => {
            st["network"] = json!("xhttp");
            st["xhttpSettings"] = json!({ "path": path, "host": g("host"), "mode": if g("mode").is_empty() { "auto".to_string() } else { g("mode") } });
        }
        "grpc" => {
            st["grpcSettings"] = json!({ "serviceName": g("serviceName"), "multiMode": g("mode") == "multi", "authority": g("authority") })
        }
        "kcp" => st["kcpSettings"] = json!({}),
        _ => {
            if g("headerType") == "http" {
                st["tcpSettings"] = json!({ "header": { "type": "http", "request": { "path": [path], "headers": { "Host": csv(&g("host")) } } } });
            }
        }
    }
    let fp = {
        let f = g("fp");
        if f.is_empty() {
            "chrome".to_string()
        } else {
            f
        }
    };
    match g("security").as_str() {
        "tls" => {
            let mut t = json!({ "serverName": g("sni"), "fingerprint": fp });
            if !g("alpn").is_empty() {
                t["alpn"] = json!(csv(&g("alpn")));
            }
            if g("allowInsecure") == "1" || g("insecure") == "1" {
                t["allowInsecure"] = json!(true);
            }
            st["security"] = json!("tls");
            st["tlsSettings"] = t;
        }
        "reality" => {
            st["security"] = json!("reality");
            st["realitySettings"] = json!({ "serverName": g("sni"), "fingerprint": fp, "publicKey": g("pbk"), "shortId": g("sid"), "spiderX": g("spx") });
        }
        _ => {}
    }
    Ok(st)
}

/// Turn a vless:// vmess:// trojan:// ss:// link into an Xray outbound (for chaining to another server).
pub fn link_outbound(link: &str) -> Result<Value, String> {
    let link = link.trim();
    let bad = || "the link is not a vless, vmess, trojan or ss link".to_string();
    if link.len() > 8192 {
        return Err("the link is too long".into());
    }
    let (scheme, rest) = link.split_once("://").ok_or_else(bad)?;
    let rest = rest.split('#').next().unwrap_or("");
    if scheme == "vmess" {
        let raw = b64_any(rest).ok_or_else(bad)?;
        let j: Value = serde_json::from_slice(&raw).map_err(|_| bad())?;
        let s = |k: &str| match &j[k] {
            Value::String(x) => x.trim().to_string(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        };
        let net = s("net");
        let mut q: HashMap<String, String> = HashMap::new();
        q.insert("type".into(), net.clone());
        q.insert(
            "security".into(),
            if s("tls") == "tls" {
                "tls".into()
            } else {
                String::new()
            },
        );
        q.insert("sni".into(), s("sni"));
        q.insert("fp".into(), s("fp"));
        q.insert("alpn".into(), s("alpn"));
        q.insert("mode".into(), s("mode"));
        if net == "grpc" {
            // 3.85: in a VMess link gRPC's mode is "type" and its authority "host" (they were read as an HTTP header)
            q.insert("serviceName".into(), s("path"));
            q.insert("mode".into(), s("type"));
            q.insert("authority".into(), s("host"));
        } else {
            q.insert("host".into(), s("host"));
            q.insert("headerType".into(), s("type"));
            q.insert("path".into(), s("path"));
        }
        let port: u16 = s("port").parse().ok().filter(|p| *p > 0).ok_or_else(bad)?;
        let (add, id) = (s("add"), s("id"));
        if add.is_empty() || id.is_empty() {
            return Err(bad());
        }
        return Ok(json!({
            "protocol": "vmess",
            "settings": { "vnext": [{ "address": add, "port": port, "users": [{ "id": id, "security": if s("scy").is_empty() { "auto".to_string() } else { s("scy") } }] }] },
            "streamSettings": client_stream(&q)?,
        }));
    }
    // 3.85: the query is split off first (an '@' in it was taken as the end of the user part)
    let (main, query) = rest.split_once('?').unwrap_or((rest, ""));
    let main = main.trim_end_matches('/');
    let q = query_map(query);
    if scheme == "ss" {
        if q.get("plugin").is_some_and(|p| !p.is_empty()) {
            return Err("Shadowsocks links with a plugin are not supported".into());
        }
        // SIP002 (method:password in base64 or plain, then @host:port), or the old whole-base64 form
        let (ui, hp) = match main.rsplit_once('@') {
            Some((ui, hp)) => {
                let ui = crate::util::pct_decode(ui);
                (
                    if ui.contains(':') {
                        ui
                    } else {
                        String::from_utf8(b64_any(&ui).ok_or_else(bad)?).map_err(|_| bad())?
                    },
                    hp.to_string(),
                )
            }
            None => {
                let all = String::from_utf8(b64_any(main).ok_or_else(bad)?).map_err(|_| bad())?;
                let (ui, hp) = all.rsplit_once('@').ok_or_else(bad)?;
                (ui.to_string(), hp.to_string())
            }
        };
        let (host, port) = split_host_port(&hp)
            .filter(|(h, p)| !h.is_empty() && *p > 0)
            .ok_or_else(bad)?;
        let (method, pass) = ui
            .split_once(':')
            .filter(|(m, p)| !m.is_empty() && !p.is_empty())
            .ok_or_else(bad)?;
        return Ok(
            json!({ "protocol": "shadowsocks", "settings": { "servers": [{ "address": host, "port": port, "method": method, "password": pass }] } }),
        );
    }
    let (userinfo, hp) = main.rsplit_once('@').ok_or_else(bad)?;
    let (host, port) = split_host_port(hp)
        .filter(|(h, p)| !h.is_empty() && *p > 0)
        .ok_or_else(bad)?;
    let cred = crate::util::pct_decode(userinfo);
    if cred.trim().is_empty() {
        return Err(bad());
    }
    if q.get("security").map(|x| x.as_str()) == Some("reality") {
        let ok = q
            .get("pbk")
            .and_then(|k| b64_any(k))
            .map(|k| k.len() == 32)
            .unwrap_or(false);
        if !ok {
            return Err("the REALITY public key (pbk) in the link is not valid".into());
        }
    }
    match scheme {
        "vless" => {
            let mut u = json!({ "id": cred, "encryption": q.get("encryption").cloned().filter(|x| !x.is_empty()).unwrap_or_else(|| "none".into()) });
            if let Some(f) = q.get("flow").filter(|f| !f.is_empty()) {
                u["flow"] = json!(f);
            }
            Ok(
                json!({ "protocol": "vless", "settings": { "vnext": [{ "address": host, "port": port, "users": [u] }] }, "streamSettings": client_stream(&q)? }),
            )
        }
        "trojan" => Ok(
            json!({ "protocol": "trojan", "settings": { "servers": [{ "address": host, "port": port, "password": cred }] }, "streamSettings": client_stream(&q)? }),
        ),
        _ => Err(bad()),
    }
}

/// Local ports of the generated client configs: SOCKS5 (with UDP) and HTTP, on 127.0.0.1 only
const CLIENT_SOCKS_PORT: u16 = 10808;
const CLIENT_HTTP_PORT: u16 = 10809;

/// A complete Xray client config for one share link (what Xray-core, v2rayNG or V2Box import as a JSON
/// profile): local SOCKS and HTTP proxies, the link's outbound, direct and block, private addresses
/// direct; DNS from the panel's DNS setting. Built from the link itself, so it always dials what the
/// link dials (the CDN address when the inbound has one).
pub fn client_config(app: &App, name: &str, link: &str) -> Result<Value, String> {
    let mut proxy = link_outbound(link)?;
    proxy["tag"] = json!("proxy");
    // a fragment link (3.65): the proxy dials through a freedom outbound that splits the TLS ClientHello
    let frag = link_fragment(link).map(|(p, l, i)| json!({ "tag": "fragment", "protocol": "freedom", "settings": { "fragment": { "packets": p, "length": l, "interval": i } } }));
    if frag.is_some() {
        if !proxy["streamSettings"].is_object() {
            proxy["streamSettings"] = json!({});
        }
        proxy["streamSettings"]["sockopt"] = json!({ "dialerProxy": "fragment" });
    }
    let dns: Vec<String> = app
        .db
        .get("dns")
        .split(',')
        .map(|x| x.trim().to_string())
        .filter(|x| x.parse::<std::net::IpAddr>().is_ok())
        .collect();
    let mut c = json!({
        "remarks": name,
        "log": { "loglevel": "warning" },
        "inbounds": [
            { "tag": "socks", "listen": "127.0.0.1", "port": CLIENT_SOCKS_PORT, "protocol": "socks",
              "settings": { "auth": "noauth", "udp": true },
              "sniffing": { "enabled": true, "destOverride": ["http", "tls", "quic"] } },
            { "tag": "http", "listen": "127.0.0.1", "port": CLIENT_HTTP_PORT, "protocol": "http", "settings": {} },
        ],
        "outbounds": [proxy, { "tag": "direct", "protocol": "freedom" }, { "tag": "block", "protocol": "blackhole" }],
        "routing": { "domainStrategy": "AsIs", "rules": [{ "type": "field", "ip": ["geoip:private"], "outboundTag": "direct" }] },
    });
    if !dns.is_empty() {
        c["dns"] = json!({ "servers": dns });
    }
    if let (Some(f), Some(o)) = (frag, c["outbounds"].as_array_mut()) {
        o.push(f);
    }
    Ok(c)
}

/// Every Xray link of a user as a full client config, in the order of the subscription
pub fn user_client_configs(app: &App, u: &User) -> Result<Vec<Value>, String> {
    links_meta(app, u)
        .into_iter()
        .map(|m| client_config(app, &m.name, &m.link))
        .collect()
}

// ------------------------------------------------------------------ inbound traffic and limits

/// Traffic of each inbound (id -> bytes), kept across restarts until the admin resets it.
pub fn ib_traffic(app: &App) -> HashMap<String, i64> {
    serde_json::from_str(&app.db.get("xray_ibt")).unwrap_or_default()
}

/// Add what each inbound moved since the server's last report (its running totals by tag).
fn count_inbounds(app: &App, sid: &str, st: &Value) {
    let Some(run) = st["run"].as_str() else {
        return;
    };
    let Some(ins) = st["inbounds"].as_object() else {
        return;
    };
    let _one = ibt_lock();
    let key = format!("xray_ibprev_{}", sid);
    let prev: Value = serde_json::from_str(&app.db.get(&key)).unwrap_or(json!({}));
    let same = prev["run"].as_str() == Some(run);
    let mut totals = ib_traffic(app);
    let mut moved = false;
    for (tag, v) in ins {
        let bytes = v.as_i64().unwrap_or(0).max(0);
        let before = if same {
            prev["inbounds"][tag].as_i64().unwrap_or(0)
        } else {
            0
        };
        let delta = if bytes >= before {
            bytes - before
        } else {
            bytes
        };
        if delta > 0 {
            if let Some(id) = tag.strip_prefix("in-") {
                let e = totals.entry(id.to_string()).or_default();
                *e = e.saturating_add(delta);
                moved = true;
            }
        }
    }
    if moved {
        app.db.set(
            "xray_ibt",
            &serde_json::to_string(&totals).unwrap_or_default(),
        );
    }
    if moved || !same {
        app.db
            .set(&key, &json!({ "run": run, "inbounds": ins }).to_string());
    }
}

/// The totals of inbounds that no longer exist go; says which
pub fn forget_inbound_totals(app: &App) -> Vec<String> {
    let live: std::collections::HashSet<String> =
        settings(app).inbounds.into_iter().map(|i| i.id).collect();
    let _one = ibt_lock();
    let mut totals = ib_traffic(app);
    let gone: Vec<String> = totals
        .keys()
        .filter(|k| !live.contains(*k))
        .cloned()
        .collect();
    if gone.is_empty() {
        return gone;
    }
    totals.retain(|k, _| live.contains(k));
    app.db.set(
        "xray_ibt",
        &serde_json::to_string(&totals).unwrap_or_default(),
    );
    gone.into_iter()
        .map(|k| format!("the traffic of the deleted inbound {}", k))
        .collect()
}

/// The inbound totals are added to by every server's report and reset by the admin: one at a time
fn ibt_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

/// "" (working), "depleted" (its traffic limit is used up) or "expired".
pub fn ib_state(ib: &Inbound, used: i64) -> &'static str {
    if ib.total_gb > 0.0 && crate::util::gb(used) >= ib.total_gb {
        "depleted"
    } else if ib.expire > 0 && now() >= ib.expire {
        "expired"
    } else {
        ""
    }
}

/// The settings with only the inbounds that may run now.
fn runnable(app: &App) -> XraySettings {
    let mut s = settings(app);
    let t = ib_traffic(app);
    // an inbound on a server whose role (gaming) does not run Xray neither runs nor gives links
    let mut allowed: HashMap<String, bool> = HashMap::new();
    s.inbounds.retain(|ib| {
        let ok = *allowed
            .entry(ib.server.clone())
            .or_insert_with(|| crate::access::server_runs(app, &ib.server, "xray"));
        ok && ib.enabled && ib_state(ib, t.get(&ib.id).copied().unwrap_or(0)).is_empty()
    });
    s
}

/// The Xray config of server `sid` and its version, or None when it runs no Xray.
pub fn cfg_for(app: &App, sid: &str) -> Option<(XrayCfg, String)> {
    if !runs_on(app, sid) {
        return None;
    }
    let s = runnable(app);
    let domain = server_domain(&s, sid);
    let c = XrayCfg {
        config: build_config(&s, sid, &users_on(app, sid)),
        version: s.version.clone(),
        certs: if domain.is_empty() {
            vec![]
        } else {
            vec![domain]
        },
    };
    let ver = sha256_hex(&serde_json::to_string(&c).unwrap_or_default())[..16].to_string();
    Some((c, ver))
}

// ------------------------------------------------------------------ share links

fn server_address(app: &App, s: &XraySettings, sid: &str) -> String {
    if let Some(x) = s.servers.iter().find(|x| x.server == sid) {
        if !x.address.trim().is_empty() {
            return x.address.trim().to_string();
        }
    }
    if sid == "local" {
        return crate::api::panel_endpoint(app);
    }
    crate::agents::seen_ip(sid).unwrap_or_default()
}

/// The share link of one inbound for one user.
pub fn link(app: &App, s: &XraySettings, ib: &Inbound, u: &User) -> Option<String> {
    if let Some(x) = cdn_view(s, ib) {
        return link_with(s, &x, u, "");
    }
    link_with(s, ib, u, &server_address(app, s, &ib.server))
}

/// The domain the CDN serves for this inbound: `cdn_address` itself when it is a domain, else (a clean
/// CDN IP) the inbound's Host, else its server's CDN domain ("" = none)
fn cdn_front(s: &XraySettings, ib: &Inbound) -> String {
    let a = ib.cdn_address.trim().trim_matches('.').to_ascii_lowercase();
    if is_domain(&a) {
        return a;
    }
    let h = ib.host.trim().trim_matches('.').to_ascii_lowercase();
    if is_domain(&h) {
        return h;
    }
    server_cdn(s, &ib.server)
}

/// The inbound as its links see it when it has a `cdn_address`: dialled at that address, with the CDN's
/// domain as Host and SNI (None = no CDN address)
fn cdn_view(s: &XraySettings, ib: &Inbound) -> Option<Inbound> {
    let addr = ib.cdn_address.trim().trim_matches('.');
    if addr.is_empty() {
        return None;
    }
    let front = cdn_front(s, ib);
    let mut x = ib.clone();
    x.link_host = addr.to_string();
    if ib.network != "grpc" && x.host.trim().is_empty() {
        x.host = front.clone();
    }
    // gRPC names the site in its :authority: through the CDN it is the CDN domain, like Host for the others
    if ib.network == "grpc" && x.authority.trim().is_empty() {
        x.authority = front.clone();
    }
    let tls = ib.security == "tls" || ib.link_tls;
    // 3.85: the CDN only has a certificate for its own domain: the SNI is always that one (a typed SNI of the
    // origin made the CDN refuse the handshake)
    if tls && !front.is_empty() {
        x.link_sni = front;
    }
    if tls && ["ws", "httpupgrade"].contains(&ib.network.as_str()) {
        // the CDN speaks WebSocket only over HTTP/1.1
        x.alpn = "http/1.1".into();
    }
    Some(x)
}

/// The fingerprints, XHTTP modes and flows Xray takes, and the short ids of REALITY (2 to 16 hex digits, even)
fn check_link_values(ib: &Inbound) -> Result<(), String> {
    const FPS: [&str; 11] = [
        "",
        "chrome",
        "firefox",
        "safari",
        "ios",
        "android",
        "edge",
        "360",
        "qq",
        "random",
        "randomized",
    ];
    if !FPS.contains(&ib.fp.as_str()) {
        return Err("fingerprint: chrome, firefox, safari, ios, android, edge, 360, qq, random or randomized".into());
    }
    if ib.network == "xhttp"
        && !["", "auto", "packet-up", "stream-up", "stream-one"].contains(&ib.mode.as_str())
    {
        return Err("XHTTP mode: auto, packet-up, stream-up or stream-one".into());
    }
    if !["", "xtls-rprx-vision"].contains(&ib.flow.as_str()) {
        return Err("flow: empty or xtls-rprx-vision".into());
    }
    let sid_ok = |x: &str| {
        x.len() <= 16 && x.len().is_multiple_of(2) && x.bytes().all(|c| c.is_ascii_hexdigit())
    };
    if !list(&ib.short_ids).iter().all(|x| sid_ok(x)) {
        return Err(
            "REALITY short ids are 2 to 16 hex digits (an even number), comma-separated".into(),
        );
    }
    Ok(())
}

/// The sockets an inbound listens on: (TCP, UDP)
pub(crate) fn ib_sockets(ib: &Inbound) -> (bool, bool) {
    match (ib.protocol.as_str(), ib.network.as_str()) {
        (_, "kcp") => (false, true),
        ("shadowsocks", _) => (true, true),
        _ => (true, false),
    }
}

/// gRPC's mode in a link: "multi" when the inbound asks for it
fn grpc_mode(ib: &Inbound) -> &'static str {
    if ib.multi_mode {
        "multi"
    } else {
        "gun"
    }
}

/// Does Xray take the user's address from the CDN's header on this inbound (a CDN-only one that can go through
/// a CDN)?
fn cdn_trusted(ib: &Inbound) -> bool {
    ib.cdn_only
        && !ib.cdn_address.trim().is_empty()
        && ["ws", "httpupgrade", "xhttp", "grpc"].contains(&ib.network.as_str())
}

/// Checks (and tidies) an inbound's `cdn_address`: a domain or an IP, an inbound that can go through a
/// CDN, a CDN domain to send when it is an IP, and not together with a typed link address
fn check_cdn_address(s: &XraySettings, ib: &mut Inbound) -> Result<(), String> {
    let a = ib.cdn_address.trim().trim_matches('.').to_ascii_lowercase();
    ib.cdn_address = a.clone();
    if ib.cdn_only && a.is_empty() {
        return Err("«only through the CDN» needs a CDN address (without one the links go straight to the server)".into());
    }
    if a.is_empty() {
        return Ok(());
    }
    if a.len() > 253 || (!is_domain(&a) && a.parse::<std::net::IpAddr>().is_err()) {
        return Err(
            "the CDN address is a domain (like cdn.example.com) or an IP of the CDN".into(),
        );
    }
    if !ib.link_host.trim().is_empty() {
        return Err("use either the CDN address or the link address, not both".into());
    }
    let front = cdn_front(s, ib);
    if front.is_empty() {
        return Err(
            "a CDN IP needs the CDN's domain: write it in Host, or give the server its CDN domain"
                .into(),
        );
    }
    let why = cdn_unfit(ib, &front);
    if !why.is_empty() {
        return Err(why.into());
    }
    Ok(())
}

fn link_with(_s: &XraySettings, ib: &Inbound, u: &User, server_addr: &str) -> Option<String> {
    let host = if !ib.link_host.trim().is_empty() {
        ib.link_host.trim().to_string()
    } else if ib.acme && ib.security == "tls" && !ib.sni.trim().is_empty() {
        ib.sni.trim().to_string()
    } else {
        server_addr.to_string()
    };
    if host.is_empty() {
        return None;
    }
    let port = if ib.link_port > 0 {
        ib.link_port
    } else {
        ib.port
    };
    let name = if ib.plain_name {
        ib.remark.clone()
    } else if ib.remark.is_empty() {
        format!("{}-{}", ib.protocol, u.username)
    } else {
        format!("{}-{}", ib.remark, u.username)
    };
    let sec = if ib.link_tls {
        "tls"
    } else if ib.security.is_empty() {
        "none"
    } else {
        ib.security.as_str()
    };
    let sni = if !ib.link_sni.is_empty() {
        ib.link_sni.clone()
    } else if ib.security == "reality" {
        list(&ib.names).into_iter().next().unwrap_or_default()
    } else {
        ib.sni.clone()
    };
    let fp = if ib.fp.is_empty() {
        "chrome".to_string()
    } else {
        ib.fp.clone()
    };
    let path = if ib.path.is_empty() {
        "/".to_string()
    } else {
        ib.path.clone()
    };
    let net = if ib.network.is_empty() {
        "tcp"
    } else {
        ib.network.as_str()
    };
    if ib.protocol == "vmess" {
        let mut v = json!({
            "v": "2", "ps": name, "add": host, "port": port.to_string(), "id": crate::creds::xray_uuid(u), "aid": "0", "scy": "auto",
            "net": net, "type": if ib.header == "http" { "http" } else { "none" }, "host": ib.host, "path": if net == "grpc" { ib.service.clone() } else { path.clone() },
            "tls": if sec == "tls" { "tls" } else { "" }, "sni": sni, "fp": if sec == "tls" { fp.as_str() } else { "" },
        });
        if net == "xhttp" {
            v["mode"] = json!(if ib.mode.is_empty() {
                "auto"
            } else {
                ib.mode.as_str()
            });
        }
        // 3.85: gRPC's mode and authority, and TLS's ALPN, as in the other links (VMess links had none)
        if net == "grpc" {
            v["type"] = json!(grpc_mode(ib));
            v["host"] = json!(ib.authority.trim());
        }
        if sec == "tls"
            && !ib.alpn.is_empty()
            && (!ib.link_tls || !ib.cdn_address.trim().is_empty())
        {
            v["alpn"] = json!(list(&ib.alpn).join(","));
        }
        return Some(format!("vmess://{}", b64_std(v.to_string().as_bytes())));
    }
    if ib.protocol == "shadowsocks" {
        let pass = if is_2022(&ib.ss_method) {
            format!("{}:{}", ib.ss_key, ss_user_key(u, &ib.ss_method))
        } else {
            crate::creds::xray_pass(u)
        };
        let ui = b64_url(format!("{}:{}", ib.ss_method, pass).as_bytes());
        return Some(format!(
            "ss://{}@{}#{}",
            ui,
            crate::util::host_port(&host, port),
            pct(&name)
        ));
    }
    let mut q: Vec<String> = vec![format!("type={}", net), format!("security={}", sec)];
    match net {
        "ws" | "httpupgrade" => {
            q.push(format!("path={}", pct(&path)));
            if !ib.host.is_empty() {
                q.push(format!("host={}", pct(&ib.host)));
            }
        }
        "xhttp" => {
            q.push(format!("path={}", pct(&path)));
            if !ib.host.is_empty() {
                q.push(format!("host={}", pct(&ib.host)));
            }
            q.push(format!(
                "mode={}",
                pct(if ib.mode.is_empty() {
                    "auto"
                } else {
                    ib.mode.as_str()
                })
            ));
        }
        "grpc" => {
            q.push(format!("serviceName={}", pct(&ib.service)));
            q.push(format!("mode={}", grpc_mode(ib)));
            if !ib.authority.trim().is_empty() {
                q.push(format!("authority={}", pct(ib.authority.trim())));
            }
        }
        _ => {
            if ib.header == "http" {
                q.push("headerType=http".into());
                q.push(format!("path={}", pct(&path)));
                if !ib.host.is_empty() {
                    q.push(format!("host={}", pct(&ib.host)));
                }
            }
        }
    }
    if sec == "tls" || sec == "reality" {
        if !sni.is_empty() {
            q.push(format!("sni={}", pct(&sni)));
        }
        q.push(format!("fp={}", pct(&fp)));
    }
    // a link-only TLS (a CDN or relay in front) gives no ALPN of the inbound's own, except the CDN's
    let alpn_ok = !ib.link_tls || !ib.cdn_address.trim().is_empty();
    if sec == "tls" && !ib.alpn.is_empty() && alpn_ok {
        q.push(format!("alpn={}", pct(&list(&ib.alpn).join(","))));
    }
    if sec == "tls" && ib.fragment {
        q.push(format!(
            "fragment={},{},{}",
            FRAGMENT.0, FRAGMENT.1, FRAGMENT.2
        ));
    }
    if sec == "reality" {
        q.push(format!("pbk={}", pct(&ib.public)));
        if let Some(sid) = list(&ib.short_ids).into_iter().next() {
            q.push(format!("sid={}", pct(&sid)));
        }
        q.push(format!(
            "spx={}",
            pct(if ib.spx.is_empty() {
                "/"
            } else {
                ib.spx.as_str()
            })
        ));
    }
    let cred = if ib.protocol == "trojan" {
        crate::creds::xray_pass(u)
    } else {
        if !ib.flow.is_empty() && net == "tcp" && ib.security != "none" {
            q.push(format!("flow={}", pct(&ib.flow)));
        }
        q.push(format!("encryption={}", pct(&vless_enc(ib).1)));
        crate::creds::xray_uuid(u)
    };
    Some(format!(
        "{}://{}@{}?{}#{}",
        ib.protocol,
        cred,
        crate::util::host_port(&host, port),
        q.join("&"),
        pct(&name)
    ))
}

/// Every Xray link of a user (empty when the user has no Xray).
pub fn user_links(app: &App, u: &User) -> Vec<(String, String)> {
    user_links_at(app, u)
        .into_iter()
        .map(|(n, l, _)| (n, l))
        .collect()
}

/// (name, link, server id) of each Xray share link of a user; each link of a server that has a tunnel
/// (Servers page) is followed by its copy through the tunnel's Iran address
fn user_links_at(app: &App, u: &User) -> Vec<(String, String, String)> {
    links_meta(app, u)
        .into_iter()
        .map(|x| (x.name, x.link, x.server))
        .collect()
}

/// (link, exit country code, via) of each Xray share link of a user: via "direct", "cdn" or "tunnel" (the copy
/// through the Iran address), for names that show the route («🇮🇷→🇩🇪 Xray»)
pub fn user_links_geo(app: &App, u: &User) -> Vec<(String, String, &'static str)> {
    links_meta(app, u)
        .into_iter()
        .map(|x| {
            let cc = crate::exitgeo::fields(app, &crate::exitgeo::xray_key(&x.server))["exit_cc"]
                .as_str()
                .unwrap_or("")
                .to_string();
            (x.link, cc, x.via)
        })
        .collect()
}

/// One link of a user with what the app needs to place it: `via` ("direct" = the server's own
/// address, "tunnel" = the copy through the Iran address) and `group` (the same for an inbound's
/// direct link and its tunnel copy, so the app shows them side by side on one row).
pub struct LinkMeta {
    pub name: String,
    pub link: String,
    pub server: String,
    pub via: &'static str,
    pub group: String,
}

fn links_meta(app: &App, u: &User) -> Vec<LinkMeta> {
    let s = runnable(app);
    if !s.on || !u.has_proto("xray") || !u.active() {
        return vec![];
    }
    let mut out = vec![];
    let nodes: HashMap<&str, Option<crate::db::Node>> = s
        .servers
        .iter()
        .map(|x| (x.server.as_str(), node_beside(app, &x.server)))
        .collect();
    let mine: Vec<&Inbound> = s
        .inbounds
        .iter()
        .filter(|ib| {
            ib.enabled
                && nodes
                    .get(ib.server.as_str())
                    .is_some_and(|n| on_server(n.as_ref(), u))
                && (ib.only.is_empty() || ib.only.contains(&u.id))
                && s.servers.iter().any(|x| x.server == ib.server)
        })
        .collect();
    let names = pretty_names(app, &s, &mine);
    for ib in mine {
        let name = names
            .get(&ib.id)
            .cloned()
            .unwrap_or_else(|| ib.remark.clone());
        let named = Inbound {
            remark: name.clone(),
            plain_name: true,
            ..ib.clone()
        };
        let Some(l) = link(app, &s, &named, u) else {
            continue;
        };
        let group = format!("{}:{}", ib.server, ib.id);
        let via = if ib.cdn_address.trim().is_empty() {
            "direct"
        } else {
            "cdn"
        };
        out.push(LinkMeta {
            name: name.clone(),
            link: l,
            server: ib.server.clone(),
            via,
            group: group.clone(),
        });
        if let Some(t) = link_tunnel(app, &s, &named, u) {
            out.push(LinkMeta {
                name: t.0,
                link: t.1,
                server: ib.server.clone(),
                via: "tunnel",
                group: group.clone(),
            });
        }
        if let Some(c) = link_cdn(&s, &named, u) {
            out.push(LinkMeta {
                name: c.0,
                link: c.1,
                server: ib.server.clone(),
                via: "cdn",
                group,
            });
        }
    }
    out
}

/// English name of a country code ("" when it is not in the list)
fn country(cc: &str) -> &'static str {
    const C: &[(&str, &str)] = &[
        ("DE", "Germany"),
        ("SE", "Sweden"),
        ("GB", "England"),
        ("NL", "Netherlands"),
        ("FI", "Finland"),
        ("FR", "France"),
        ("TR", "Turkey"),
        ("US", "USA"),
        ("CA", "Canada"),
        ("AE", "UAE"),
        ("AM", "Armenia"),
        ("GE", "Georgia"),
        ("AZ", "Azerbaijan"),
        ("RU", "Russia"),
        ("PL", "Poland"),
        ("AT", "Austria"),
        ("CH", "Switzerland"),
        ("IT", "Italy"),
        ("ES", "Spain"),
        ("PT", "Portugal"),
        ("NO", "Norway"),
        ("DK", "Denmark"),
        ("BE", "Belgium"),
        ("IE", "Ireland"),
        ("CZ", "Czechia"),
        ("RO", "Romania"),
        ("BG", "Bulgaria"),
        ("HU", "Hungary"),
        ("GR", "Greece"),
        ("CY", "Cyprus"),
        ("LT", "Lithuania"),
        ("LV", "Latvia"),
        ("EE", "Estonia"),
        ("UA", "Ukraine"),
        ("MD", "Moldova"),
        ("RS", "Serbia"),
        ("KZ", "Kazakhstan"),
        ("QA", "Qatar"),
        ("SA", "Saudi Arabia"),
        ("BH", "Bahrain"),
        ("OM", "Oman"),
        ("IQ", "Iraq"),
        ("IN", "India"),
        ("SG", "Singapore"),
        ("JP", "Japan"),
        ("HK", "Hong Kong"),
        ("KR", "Korea"),
        ("AU", "Australia"),
        ("IR", "Iran"),
        ("LU", "Luxembourg"),
        ("IS", "Iceland"),
        ("SK", "Slovakia"),
        ("SI", "Slovenia"),
        ("HR", "Croatia"),
        ("AL", "Albania"),
        ("MK", "North Macedonia"),
    ];
    let c = cc.trim().to_ascii_uppercase();
    C.iter().find(|x| x.0 == c).map(|x| x.1).unwrap_or("")
}

/// The name of each link in the apps, short: the flag and the country of where it leaves to the internet
/// and the protocol («🇩🇪 Germany · Trojan»); two of one kind on one server get the transport («VLESS XHTTP»),
/// and the port when that is not enough. Its tunnel copy is the same with the Iran flag first (`link_tunnel`).
fn pretty_names(app: &App, _s: &XraySettings, list: &[&Inbound]) -> HashMap<String, String> {
    let proto = |ib: &Inbound| -> String {
        match ib.protocol.as_str() {
            "vless" => "VLESS",
            "vmess" => "VMess",
            "trojan" => "Trojan",
            "shadowsocks" => "SS",
            p => return p.to_uppercase(),
        }
        .to_string()
    };
    let net = |ib: &Inbound| match ib.network.as_str() {
        "grpc" => "gRPC",
        "xhttp" => "XHTTP",
        "ws" => "WS",
        "httpupgrade" => "HTTPUpgrade",
        "kcp" => "mKCP",
        _ => "TCP",
    };
    let mut out = HashMap::new();
    for ib in list {
        let geo = crate::exitgeo::fields(app, &crate::exitgeo::xray_key(&ib.server));
        let cc = geo["exit_cc"].as_str().unwrap_or("").to_string();
        let place = match country(&cc) {
            "" => crate::agents::server_names(app)
                .get(&ib.server)
                .cloned()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| {
                    if ib.server == "local" {
                        "Main".into()
                    } else {
                        ib.server.clone()
                    }
                }),
            c => c.to_string(),
        };
        let flag = crate::amnezia::flag(&cc);
        let same: Vec<&&Inbound> = list
            .iter()
            .filter(|x| x.server == ib.server && proto(x) == proto(ib))
            .collect();
        let kind = if same.len() < 2 {
            proto(ib)
        } else if same.iter().filter(|x| net(x) == net(ib)).count() < 2 {
            format!("{} {}", proto(ib), net(ib))
        } else {
            format!("{} {} {}", proto(ib), net(ib), ib.port)
        };
        let name = if flag.is_empty() {
            format!("{} · {}", place, kind)
        } else {
            format!("{} {} · {}", flag, place, kind)
        };
        out.insert(ib.id.clone(), name);
    }
    out
}

/// (name, link) of an inbound's copy through its server's tunnel: the Iran address and the port it carries
/// to this inbound; TLS keeps the server's own name. None = the server has no tunnel, or the link already
/// goes through another address (a CDN or a typed link address).
fn link_tunnel(app: &App, s: &XraySettings, ib: &Inbound, u: &User) -> Option<(String, String)> {
    if !ib.link_host.trim().is_empty() || ib.link_port > 0 || !ib.cdn_address.trim().is_empty() {
        return None;
    }
    let tw = crate::twin::of_server(app, &ib.server, ib.port, ib.network != "kcp")?;
    let own = server_address(app, s, &ib.server);
    let mut x = ib.clone();
    x.link_host = tw.host.clone();
    // only when a tunnel really brings this inbound's port to the server (else the copy never connects)
    x.link_port = tw.carried(app, ib.port, ib.network != "kcp")?;
    let tls = ib.security == "tls" || ib.link_tls;
    let own_name = if ib.acme && !ib.sni.trim().is_empty() {
        ib.sni.trim().to_string()
    } else {
        own
    };
    if tls
        && x.link_sni.is_empty()
        && ib.sni.trim().is_empty()
        && own_name.parse::<std::net::IpAddr>().is_err()
        && !own_name.is_empty()
    {
        x.link_sni = own_name;
    }
    let base = if ib.remark.is_empty() {
        ib.protocol.clone()
    } else {
        ib.remark.clone()
    };
    // the tunnel copy: the Iran flag first, then the arrow to where it leaves
    let name = format!("🇮🇷→{}", base);
    x.remark = name.clone();
    let l = link_with(s, &x, u, "")?;
    Some((name, l))
}

/// (name, link) of an inbound's copy through its server's CDN domain: None when the inbound's CDN switch
/// is off, its server has no CDN domain, or the inbound cannot go through a CDN (`cdn_unfit`).
fn link_cdn(s: &XraySettings, ib: &Inbound, u: &User) -> Option<(String, String)> {
    // with its own CDN address the main link already goes through the CDN
    if !ib.cdn || !ib.cdn_address.trim().is_empty() {
        return None;
    }
    let cdn = server_cdn(s, &ib.server);
    if cdn.is_empty() || !cdn_unfit(ib, &cdn).is_empty() {
        return None;
    }
    let mut x = ib.clone();
    x.link_host = cdn.clone();
    x.link_port = 0;
    x.link_tls = false;
    if ib.network != "grpc" {
        x.host = cdn.clone();
    }
    if ib.security == "tls" {
        x.link_sni = cdn.clone();
        // the CDN speaks WebSocket only over HTTP/1.1; the rest: what the client picks
        x.alpn = if ["ws", "httpupgrade"].contains(&ib.network.as_str()) {
            "http/1.1".into()
        } else {
            String::new()
        };
    }
    let base = if ib.remark.is_empty() {
        ib.protocol.clone()
    } else {
        ib.remark.clone()
    };
    let name = format!("{} · CDN", base);
    x.remark = name.clone();
    let l = link_with(s, &x, u, "")?;
    Some((name, l))
}

/// Each link carries where its traffic leaves to the internet (exit_cc, exit_city, exit_lat,
/// exit_lon), so the app can name it by its place and put it on the map before the first connect.
pub fn sub_info(app: &App, u: &User) -> Value {
    let v: Vec<Value> = links_meta(app, u)
        .into_iter()
        .map(|m| {
            // via and group: the app puts each link in its tunnel or direct cell, the two of one inbound on one row
            let mut x = json!({ "name": m.name, "link": m.link, "via": m.via, "group": m.group });
            if let (Some(o), Some(e)) = (
                x.as_object_mut(),
                crate::exitgeo::fields(app, &crate::exitgeo::xray_key(&m.server)).as_object(),
            ) {
                o.extend(e.clone());
            }
            x
        })
        .collect();
    if v.is_empty() {
        Value::Null
    } else {
        json!(v)
    }
}

/// (server id, host) of where the traffic of each Xray server that has a link leaves to the
/// internet: the host of the default outbound when everything goes on to another server, else the
/// server itself.
pub fn exit_hosts(app: &App) -> Vec<(String, String)> {
    let s = runnable(app);
    if !s.on {
        return vec![];
    }
    let via = s
        .outs
        .iter()
        .find(|o| !s.default_out.is_empty() && o.tag == s.default_out)
        .and_then(|o| match o.kind.as_str() {
            "socks" | "http" => Some(o.address.trim().to_string()),
            "link" if !o.link.trim().starts_with("vmess://") => Some(crate::exitgeo::host_of_url(
                o.link.trim().split('?').next().unwrap_or(""),
            )),
            _ => None,
        });
    s.servers
        .iter()
        .filter(|x| {
            s.inbounds
                .iter()
                .any(|ib| ib.enabled && ib.server == x.server)
        })
        .map(|x| {
            let own = if x.server == "local" {
                app.env
                    .get("DOMAIN")
                    .cloned()
                    .unwrap_or_default()
                    .trim()
                    .to_string()
            } else {
                crate::agents::seen_ip(&x.server).unwrap_or_else(|| x.address.trim().to_string())
            };
            (
                x.server.clone(),
                via.clone().filter(|h| !h.is_empty()).unwrap_or(own),
            )
        })
        .collect()
}

// ------------------------------------------------------------------ status / usage

fn last_status() -> &'static Mutex<HashMap<String, (i64, Value)>> {
    static S: OnceLock<Mutex<HashMap<String, (i64, Value)>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn ingest(app: &App, sid: &str, st: &Value) {
    if st.is_null() {
        last_status()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(sid);
        return;
    }
    last_status()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(sid.to_string(), (now(), st.clone()));
    note_traffic(sid, st, now());
    note_ips(sid, st, now());
    crate::xray::usage::count_usage(app, &format!("xray_prev_{}", sid), st);
    count_inbounds(app, sid, st);
    // online now: the users whose traffic moved since the previous read
    if let Some(on) = st["online"].as_array() {
        for id in on.iter().filter_map(|x| x.as_i64()) {
            if let Err(e) = app
                .db
                .exec("UPDATE users SET last_seen=?1 WHERE id=?2", &[&now(), &id])
            {
                eprintln!("xray: last seen of user {}: {}", id, e);
            }
        }
    }
}

/// Per (server, user): Xray's traffic counter, when it first and last moved, and the counter's run
type Seen = HashMap<(String, i64), (u64, i64, i64, String)>;

fn seen() -> &'static Mutex<Seen> {
    static S: OnceLock<Mutex<Seen>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// A server's report: whose Xray traffic moved since the previous one
fn note_traffic(sid: &str, st: &Value, now: i64) {
    let run = st["run"].as_str().unwrap_or("").to_string();
    let mut s = seen().lock().unwrap_or_else(|e| e.into_inner());
    for (id, v) in st["users"].as_object().into_iter().flatten() {
        let Ok(id) = id.parse::<i64>() else { continue };
        let total = v
            .as_array()
            .and_then(|a| a.first())
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        let e = s
            .entry((sid.to_string(), id))
            .or_insert((total, 0, 0, run.clone()));
        let moved = if e.3 != run || total < e.0 {
            total
        } else {
            total - e.0
        };
        if moved > 0 {
            // a new stretch of traffic after a quiet minute starts again
            if now - e.2 >= 60 {
                e.1 = now;
            }
            e.2 = now;
        }
        e.0 = total;
        e.3 = run.clone();
    }
    // 3.85: users this server no longer reports (deleted, taken off) go once quiet for 10 minutes
    let reported: std::collections::HashSet<i64> = st["users"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(id, _)| id.parse().ok())
        .collect();
    s.retain(|(s2, id), e| s2 != sid || reported.contains(id) || now - e.2 < 600);
}

/// How long a server's last report counts as current (3.85: reports come every 15 s plus the time a deploy takes;
/// 30 s made a server that was a little late drop out of the count)
const STATUS_FRESH: i64 = 45;
/// How long an address Xray last listed still counts as a device (3.85: was 15 s, shorter than the time between
/// two reports, so devices kept falling out of the count between reports)
const IP_FRESH: i64 = 35;

/// Per (server, user, address): when Xray first and last listed it as an open connection
type IpSeen = HashMap<(String, i64, String), (i64, i64)>;

fn ip_seen() -> &'static Mutex<IpSeen> {
    static S: OnceLock<Mutex<IpSeen>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// A server's report of the addresses each user has open connections from (newer Xray builds)
fn note_ips(sid: &str, st: &Value, now: i64) {
    let Some(o) = st["online_ips"].as_object() else {
        return;
    };
    let mut s = ip_seen().lock().unwrap_or_else(|e| e.into_inner());
    for (id, ips) in o {
        let Ok(id) = id.parse::<i64>() else { continue };
        for ip in ips
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str())
        {
            let e = s
                .entry((sid.to_string(), id, ip.to_string()))
                .or_insert((now, now));
            // gone for a minute: a new connection starts again
            if now - e.1 >= 60 {
                e.0 = now;
            }
            e.1 = now;
        }
    }
    s.retain(|_, e| now - e.1 < 600);
}

/// Live Xray connections for the connection limit (user, "x:<server>", "xray", devices), the addresses
/// of each user's devices oldest first, and the servers that reported lately. A device is an address
/// with open connections listed in reports at least 10 s apart (an app's ping is one short connection);
/// devices dropped by the limit are not counted. With an older Xray (no online stats), or through the Iran tunnel
/// (no address listed), a user counts as one device while its traffic keeps moving.
#[allow(clippy::type_complexity)]
pub fn live_units(
    now: i64,
) -> (
    Vec<(i64, String, String, i64)>,
    HashMap<(i64, String, String), Vec<String>>,
    std::collections::HashSet<String>,
) {
    let (fresh, by_ip): (
        std::collections::HashSet<String>,
        std::collections::HashSet<String>,
    ) = {
        let st = last_status().lock().unwrap_or_else(|e| e.into_inner());
        let fresh: std::collections::HashSet<String> = st
            .iter()
            .filter(|(_, (t, _))| now - t < STATUS_FRESH)
            .map(|(k, _)| k.clone())
            .collect();
        let by_ip = st
            .iter()
            .filter(|(k, (_, v))| fresh.contains(*k) && v["online_ips"].is_object())
            .map(|(k, _)| k.clone())
            .collect();
        (fresh, by_ip)
    };
    let lim = crate::sync::limits()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut devs: HashMap<(i64, String), Vec<(i64, String)>> = HashMap::new();
    for ((sid, id, ip), (first, last)) in ip_seen().lock().unwrap_or_else(|e| e.into_inner()).iter()
    {
        let node = format!("x:{}", sid);
        if by_ip.contains(sid)
            && now - last < IP_FRESH
            && last - first >= 10
            && !lim.is_dropped(*id, &node, "xray", ip)
        {
            devs.entry((*id, node))
                .or_default()
                .push((*first, ip.clone()));
        }
    }
    let mut units = vec![];
    let mut eps = HashMap::new();
    for ((id, node), mut v) in devs {
        v.sort();
        // 3.77.3: a device is a network, not an address: a phone behind a carrier's NAT (Iran and Turkey mobile) opens
        // its connections from many addresses of one pool, and the Iran tunnel's copies arrive from the tunnel's
        // address. Counting addresses made one phone «11 connections» and the limit then dropped its own addresses.
        let ips: Vec<String> = v.into_iter().map(|x| x.1).collect();
        units.push((
            id,
            node.clone(),
            "xray".to_string(),
            device_nets(&ips) as i64,
        ));
        eps.insert((id, node, "xray".to_string()), ips);
    }
    // 3.77.4: a connection that comes through the Iran tunnel reaches Xray from this server itself (127.0.0.1), which
    // Xray's online list leaves out: the user had traffic but no address, so the panel showed them offline and never
    // counted the connection. Moving traffic without a listed address is one device (no address: nothing to drop).
    let by_addr: std::collections::HashSet<(i64, String)> =
        units.iter().map(|u| (u.0, u.1.clone())).collect();
    let mut s = seen().lock().unwrap_or_else(|e| e.into_inner());
    s.retain(|(sid, _), e| now - e.2 < 600 || fresh.contains(sid));
    units.extend(
        s.iter()
            .filter(|((sid, id), e)| {
                fresh.contains(sid)
                    && !by_addr.contains(&(*id, format!("x:{}", sid)))
                    && e.2 > 0
                    && now - e.2 < 60
                    && e.2 - e.1 >= 10
            })
            .map(|((sid, id), _)| (*id, format!("x:{}", sid), "xray".to_string(), 1)),
    );
    (
        units,
        eps,
        fresh.into_iter().map(|k| format!("x:{}", k)).collect(),
    )
}

/// The network of an address that counts as one device: IPv4 /16, IPv6 /48 (a carrier's NAT pool or a home's
/// prefix); private, loopback and carrier-grade NAT ranges (a tunnel arriving from inside) are one network.
pub fn ip_net(ip: &str) -> String {
    match ip
        .trim()
        .trim_start_matches('[')
        .split(']')
        .next()
        .unwrap_or("")
        .parse::<std::net::IpAddr>()
    {
        Ok(std::net::IpAddr::V4(a)) => {
            let o = a.octets();
            if a.is_private() || a.is_loopback() || (o[0] == 100 && (64..128).contains(&o[1])) {
                "local".into()
            } else {
                format!("{}.{}", o[0], o[1])
            }
        }
        Ok(std::net::IpAddr::V6(a)) => match a.to_ipv4_mapped() {
            Some(v4) => ip_net(&v4.to_string()),
            None => {
                let g = a.segments();
                format!("{:x}:{:x}:{:x}", g[0], g[1], g[2])
            }
        },
        Err(_) => ip.to_string(),
    }
}

/// How many devices a list of addresses is: its distinct networks (`ip_net`)
pub fn device_nets(ips: &[String]) -> usize {
    let mut n: Vec<String> = ips.iter().map(|i| ip_net(i)).collect();
    n.sort();
    n.dedup();
    n.len()
}

/// The users whose Xray is shut on server `sid` by the connection limit
pub fn shut_on(sid: &str) -> Vec<i64> {
    crate::sync::limits()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .shut_on(&format!("x:{}", sid), "xray")
}

/// Extra devices dropped on server `sid`: (user, address)
pub fn ip_blocks(sid: &str) -> Vec<(i64, String)> {
    crate::sync::limits()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .dropped_on(&format!("x:{}", sid), "xray")
}

/// The panel server itself can run Xray too: deploy and count here every 15 seconds.
pub async fn local_loop(app: Arc<App>) {
    let mut last_err = String::new();
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
        // 3.85: a panel being moved leaves Xray as it is, like the sync loop (the new panel takes over from the backup)
        if crate::migrate::frozen() {
            continue;
        }
        let cfg = cfg_for(&app, "local");
        if cfg.is_none() && !std::path::Path::new(super::UNIT).exists() {
            continue;
        }
        let force = take_repair("local") && cfg.is_some();
        let r = tokio::task::spawn_blocking(move || {
            let applied = super::applied_ver();
            let prep = if force { super::repair_prep() } else { Ok(()) };
            let res = prep.and_then(|_| match &cfg {
                Some((c, v)) if force || *v != applied || !super::running() => {
                    super::deploy(Some((c, v)), None)
                }
                Some(_) => Ok(()),
                None => super::deploy(None, None),
            });
            (res, super::status())
        })
        .await;
        let (block, ips) = (shut_on("local"), ip_blocks("local"));
        if let Err(e) = tokio::task::spawn_blocking(move || {
            super::set_blocked(&block);
            super::set_ip_blocks(&ips);
        })
        .await
        {
            eprintln!("xray: the block task failed: {}", e);
        }
        if let Ok((res, mut st)) = r {
            match res {
                Err(e) => {
                    // the same error is logged once, not on every round
                    if e != last_err {
                        eprintln!("xray: {}", e);
                        last_err = e.clone();
                    }
                    // 3.85: a failed install has no status yet: the error is shown all the same
                    if !st.is_object() {
                        st = json!({});
                    }
                    st["deploy_error"] = json!(e);
                }
                Ok(()) => last_err.clear(),
            }
            ingest(&app, "local", &st);
        }
    }
}

// ------------------------------------------------------------------ repair (asked in the panel)

fn repairs() -> &'static Mutex<std::collections::HashSet<String>> {
    static S: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// Was a repair asked for this server? (asked once: reading it clears it)
pub fn take_repair(sid: &str) -> bool {
    repairs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(sid)
}

/// Seconds since the server last reported (None = never since the panel started)
fn report_age(sid: &str) -> Option<i64> {
    last_status()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(sid)
        .map(|(at, _)| now() - *at)
}

async fn repair_server(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    let s = settings(&app);
    if !s.servers.iter().any(|x| x.server == id) {
        return err(StatusCode::NOT_FOUND, "this server is not an Xray server");
    }
    if cfg_for(&app, &id).is_none() {
        return err(
            StatusCode::BAD_REQUEST,
            "nothing runs on this server: Xray is off, or the server has no inbound that is on",
        );
    }
    repairs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id.clone());
    let age = report_age(&id);
    Json(json!({ "ok": true, "waiting": age.map(|a| a > 60).unwrap_or(true), "age": age }))
        .into_response()
}

// ------------------------------------------------------------------ REALITY targets

/// Sites the inbound editor suggests as a REALITY target: big sites abroad, then Iranian ones. Any of them
/// may stop fitting (no TLS 1.3, no HTTP/2, blocked, moved to a shared CDN), so the editor tests them before one is
/// picked. The page reads this list from the panel (`targets`).
pub const REALITY_TARGETS: &[&str] = &[
    "www.samsung.com:443",
    "www.amd.com:443",
    "www.dell.com:443",
    "www.lenovo.com:443",
    "www.microsoft.com:443",
    "dl.google.com:443",
    "www.apple.com:443",
    "www.yahoo.com:443",
    "www.cisco.com:443",
    "www.intel.com:443",
    "www.oracle.com:443",
    "www.digikala.com:443",
    "www.aparat.com:443",
    "divar.ir:443",
    "www.filimo.com:443",
    "www.namava.ir:443",
];

/// The big CDNs that serve any of their sites from any of their addresses, each with a site of its own: a target
/// whose address also answers, with a valid certificate, for that site is on that CDN
const RELAY_PROBES: &[(&str, &str)] = &[
    ("Cloudflare", "www.cloudflare.com"),
    ("CloudFront", "docs.aws.amazon.com"),
    ("Akamai", "www.akamai.com"),
    ("Fastly", "www.fastly.com"),
];

/// Why a target on a shared CDN is refused
fn relay_error(cdn: &str) -> String {
    format!("this site is on {}: strangers could reach every other site of that CDN through your server and use up its traffic; pick a site with servers of its own", cdn)
}

type Relays = HashMap<String, (String, String)>;

/// Inbound id -> (its target when it was looked at, the CDN it is on)
fn relays() -> &'static Mutex<Relays> {
    static R: OnceLock<Mutex<Relays>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// The shared CDN the REALITY target of an inbound is on ("" = none, or not looked at yet). What was found belongs to
/// the target it was found for: one that was changed since is not called a relay any more
fn relay_of(ib: &Inbound) -> String {
    relays()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&ib.id)
        .filter(|x| ib.security == "reality" && x.0 == ib.dest.trim())
        .map(|x| x.1.clone())
        .unwrap_or_default()
}

/// Every running REALITY inbound whose target is on a shared CDN: (id, name, server, target)
pub fn relayed_targets(app: &App) -> Vec<(String, String, String, String)> {
    runnable(app)
        .inbounds
        .into_iter()
        .filter(|ib| ib.enabled && !relay_of(ib).is_empty())
        .map(|ib| (ib.id, ib.remark, ib.server, ib.dest))
        .collect()
}

/// Looks at the targets of the running REALITY inbounds every hour (a site can move to a CDN any day)
pub async fn watch_targets(app: Arc<App>) {
    tokio::time::sleep(std::time::Duration::from_secs(45)).await;
    loop {
        let mut found: Relays = HashMap::new();
        for ib in runnable(&app)
            .inbounds
            .into_iter()
            .filter(|ib| ib.enabled && ib.security == "reality")
        {
            let target = ib.dest.trim().to_string();
            match shared_cdn(&target).await {
                Ok(Some(cdn)) => {
                    found.insert(ib.id, (target, cdn.to_string()));
                }
                Ok(None) => {}
                // the site cannot be looked at now: what was found before stays
                Err(_) => {
                    let was = relays()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&ib.id)
                        .cloned();
                    if let Some(w) = was.filter(|w| w.0 == target) {
                        found.insert(ib.id, w);
                    }
                }
            }
        }
        *relays().lock().unwrap_or_else(|e| e.into_inner()) = found;
        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
    }
}

/// The addresses of "host[:port]" (public ones only: a target is never this server or a private network)
async fn target_addrs(target: &str) -> Result<Vec<std::net::SocketAddr>, String> {
    let (host, port) = split_target(target)?;
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        crate::util::public_host(&host, port, false),
    )
    .await
    .map_err(|_| "timeout".to_string())?
}

/// The shared CDN `target` is on, if any: by its address (Cloudflare names its own), else by asking the address for a
/// site of each CDN
async fn shared_cdn(target: &str) -> Result<Option<&'static str>, String> {
    let addrs = target_addrs(target).await?;
    if addrs
        .iter()
        .any(|a| super::cdn_edge(&a.ip().to_canonical().to_string()))
    {
        return Ok(Some(RELAY_PROBES[0].0));
    }
    let Some(addr) = addrs.first().copied() else {
        return Ok(None);
    };
    let (host, _) = split_target(target)?;
    let tries = RELAY_PROBES
        .iter()
        // the site itself is no proof
        .filter(|(_, site)| !site.eq_ignore_ascii_case(&host))
        .map(|(cdn, site)| async move {
            tls_to(addr, site, std::time::Duration::from_secs(5))
                .await
                .is_ok()
                .then_some(*cdn)
        });
    let own = RELAY_PROBES
        .iter()
        .find(|(_, site)| site.eq_ignore_ascii_case(&host))
        .map(|(cdn, _)| *cdn);
    Ok(futures_util::future::join_all(tries)
        .await
        .into_iter()
        .flatten()
        .next()
        .or(own))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RealityTest {
    targets: Vec<String>,
}

/// POST /api/xray/reality/test {targets: [] = the suggested ones}: can each one be a REALITY target?
/// Tested from the panel server: TLS 1.3 with a valid certificate for the name, HTTP/2 offered, and not on a CDN that
/// serves other people's sites too.
async fn reality_test(State(app): St, h: HeaderMap, Json(b): Json<RealityTest>) -> Response {
    guard!(app, h, "nodes");
    let list: Vec<String> = if b.targets.is_empty() {
        REALITY_TARGETS.iter().map(|s| s.to_string()).collect()
    } else {
        b.targets
            .into_iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .take(40)
            .collect()
    };
    let tasks: Vec<_> = list
        .into_iter()
        .map(|t| {
            tokio::spawn(async move {
                let (r, cdn) = tokio::join!(probe_reality(&t), shared_cdn(&t));
                (t, r, cdn.ok().flatten())
            })
        })
        .collect();
    let mut out = Vec::new();
    for task in tasks {
        if let Ok((t, r, cdn)) = task.await {
            out.push(match r {
                Ok((ms, h2)) => json!({ "target": t, "ok": h2 && cdn.is_none(), "tls13": true, "h2": h2, "ms": ms, "cdn": cdn }),
                Err(e) => json!({ "target": t, "ok": false, "error": e }),
            });
        }
    }
    Json(json!({ "results": out })).into_response()
}

/// "host[:port]" → the TLS 1.3 handshake time in ms and whether HTTP/2 was picked
async fn probe_reality(target: &str) -> Result<(u64, bool), String> {
    let (host, _) = split_target(target)?;
    let t0 = std::time::Instant::now();
    let addr = target_addrs(target)
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| "the name does not resolve".to_string())?;
    let left = std::time::Duration::from_secs(5).saturating_sub(t0.elapsed());
    let t0 = std::time::Instant::now();
    let h2 = tls_to(addr, &host, left).await?;
    Ok((t0.elapsed().as_millis() as u64, h2))
}

/// A TLS 1.3 handshake with `addr` for the site `host`, its certificate checked, within `limit`: was HTTP/2 picked
async fn tls_to(
    addr: std::net::SocketAddr,
    host: &str,
    limit: std::time::Duration,
) -> Result<bool, String> {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let mut cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .map_err(|e| e.to_string())?
    .with_root_certificates(roots)
    .with_no_client_auth();
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let name = rustls::pki_types::ServerName::try_from(host.to_string())
        .map_err(|_| "bad name".to_string())?;
    let go = async {
        let tcp = tokio::net::TcpStream::connect(addr)
            .await
            .map_err(|e| format!("connect: {}", e))?;
        let tls = tokio_rustls::TlsConnector::from(Arc::new(cfg))
            .connect(name, tcp)
            .await
            .map_err(|e| format!("tls: {}", e))?;
        Ok::<bool, String>(tls.get_ref().1.alpn_protocol() == Some(b"h2".as_slice()))
    };
    tokio::time::timeout(limit, go)
        .await
        .map_err(|_| "timeout".to_string())?
}

fn split_target(t: &str) -> Result<(String, u16), String> {
    let t = t.trim();
    match t.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() => Ok((
            h.to_string(),
            p.parse::<u16>().map_err(|_| "bad port".to_string())?,
        )),
        _ if !t.is_empty() && !t.contains(':') => Ok((t.to_string(), 443)),
        _ => Err("bad target".into()),
    }
}

// ------------------------------------------------------------------ admin API

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/api/xray", get(get_all).put(put_settings))
        .route("/api/xray/servers", post(put_server))
        .route("/api/xray/servers/:id", delete(del_server))
        .route("/api/xray/servers/:id/repair", post(repair_server))
        .route("/api/xray/inbounds", post(put_inbound))
        .route("/api/xray/inbounds/:id", delete(del_inbound))
        .route("/api/xray/inbounds/:id/reset", post(reset_inbound))
        .route("/api/xray/inbounds/:id/clone", post(clone_inbound))
        .route("/api/xray/inbounds/:id/clients", get(inbound_clients))
        .route("/api/xray/inbounds/:id/json", get(inbound_preview))
        .route(
            "/api/xray/inbounds/:id/client/:uid",
            get(inbound_client_config),
        )
        .route("/api/xray/outs/check", post(check_out))
        .route("/api/xray/keys", post(new_keys))
        .route("/api/xray/reality/test", post(reality_test))
        .route("/api/xray/config/:id", get(preview))
        .route("/tunnel/xraybin", post(agent_xraybin))
}

async fn get_all(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    let s = settings(&app);
    let mut names = crate::agents::server_names(&app);
    names.insert(
        "local".into(),
        app.env
            .get("LOCAL_NAME")
            .cloned()
            .filter(|x| !x.is_empty())
            .unwrap_or_else(|| "Main".into()),
    );
    let locs = crate::agents::server_locs(&app);
    let st = last_status()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let servers: Vec<Value> = s
        .servers
        .iter()
        .map(|x| {
            let (at, status) = st.get(&x.server).cloned().unwrap_or((0, Value::Null));
            json!({ "server": x.server, "name": names.get(&x.server).cloned().unwrap_or_default(), "address": x.address,
                "effective": server_address(&app, &s, &x.server), "status": status, "status_at": at, "ssl": x.ssl,
                "domain": server_domain(&s, &x.server), "cdn": server_cdn(&s, &x.server) })
        })
        .collect();
    let users = xray_users(&app);
    let nodes: HashMap<&str, Option<crate::db::Node>> = s
        .servers
        .iter()
        .map(|x| (x.server.as_str(), node_beside(&app, &x.server)))
        .collect();
    let totals = ib_traffic(&app);
    let inbounds: Vec<Value> = s
        .inbounds
        .iter()
        .map(|ib| {
            let mut v = serde_json::to_value(ib).unwrap_or(json!({}));
            let node = nodes.get(ib.server.as_str()).and_then(|n| n.as_ref());
            v["clients"] = json!(users
                .iter()
                .filter(|u| (ib.only.is_empty() || ib.only.contains(&u.id)) && on_server(node, u))
                .count());
            // its REALITY target sits on a CDN that serves other sites too (which one)
            v["relay"] = json!(relay_of(ib));
            let used = totals.get(&ib.id).copied().unwrap_or(0);
            v["traffic"] = json!(used);
            v["state"] = json!(ib_state(ib, used));
            // automatic SSL: the server says which certificates it has (and why one failed)
            if ib.acme {
                if let Some((_, sv)) = st.get(&ib.server) {
                    let have = sv["certs"]
                        .as_array()
                        .map(|a| a.iter().any(|d| d.as_str() == Some(ib.sni.as_str())))
                        .unwrap_or(false);
                    v["cert_err"] = sv["cert_errors"][&ib.sni].clone();
                    if !have && ib.enabled && v["state"] == "" {
                        v["state"] = json!("nocert");
                    }
                }
            }
            v["server_name"] = json!(names.get(&ib.server).cloned().unwrap_or_default());
            // can it go through a CDN ("" = yes), and is its CDN copy really in the users' links
            let cdn = server_cdn(&s, &ib.server);
            v["cdn_unfit"] = json!(cdn_unfit(ib, &cdn));
            v["cdn_live"] = json!(ib.cdn && !cdn.is_empty() && cdn_unfit(ib, &cdn).is_empty());
            // the private keys never leave the panel in a listing
            v["key"] = json!(if ib.key.is_empty() { "" } else { "set" });
            v["private"] = json!(if ib.private.is_empty() { "" } else { "set" });
            v["enc_private"] = json!(if ib.enc_private.is_empty() { "" } else { "set" });
            v
        })
        .collect();
    let all_users = app.db.users();
    let uname: HashMap<i64, String> = all_users
        .iter()
        .map(|u| (u.id, u.username.clone()))
        .collect();
    let mut online = vec![];
    for (sid, (_, v)) in st.iter() {
        for id in v["online"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_i64())
        {
            online.push(json!({ "id": id, "name": uname.get(&id).cloned().unwrap_or_else(|| format!("#{}", id)), "server": names.get(sid).cloned().unwrap_or_default() }));
        }
    }
    Json(json!({
        "on": s.on, "version": s.version, "block_private": s.block_private, "block_bt": s.block_bt, "rules": s.rules, "outbounds": masked_text(&s.outbounds),
        "log_level": s.log_level, "domain_strategy": s.domain_strategy, "dns": s.dns, "ipv4": s.ipv4, "block_ads": s.block_ads, "block_ir": s.block_ir,
        "rule_list": s.rule_list, "outs": s.outs.iter().map(|o| { let mut v = serde_json::to_value(masked_out(o)).unwrap_or(json!({})); v["error"] = json!(out_json(o, s.ipv4).err()); v }).collect::<Vec<_>>(),
        "default_out": s.default_out, "online": online,
        // the values that count while a field is empty, and the one Xray release the servers install
        "defaults": { "handshake": POLICY_DEFAULT.0, "conn_idle": POLICY_DEFAULT.1, "uplink_only": POLICY_DEFAULT.2, "downlink_only": POLICY_DEFAULT.3 },
        "pinned": crate::release::XRAY_VERSION, "targets": REALITY_TARGETS,
        "access_log": s.access_log, "handshake": s.handshake, "conn_idle": s.conn_idle, "uplink_only": s.uplink_only, "downlink_only": s.downlink_only,
        "servers": servers, "inbounds": inbounds, "users": users.len(),
        "agents": names.iter().map(|(k, v)| json!({ "id": k, "name": v, "loc": locs.get(k).map(|x| x.0.clone()).unwrap_or_default() })).collect::<Vec<_>>(),
        "user_list": all_users.iter().filter(|u| u.has_proto("xray")).map(|u| json!({ "id": u.id, "name": u.username })).collect::<Vec<_>>(),
    }))
    .into_response()
}

/// Tags of the server config's own inbounds and outbounds
const RESERVED_TAGS: [&str; 6] = ["direct", "block", "api", "proxy", "fragment", "dns-out"];

fn json_array_ok(t: &str) -> bool {
    t.trim().is_empty() || matches!(serde_json::from_str::<Value>(t), Ok(Value::Array(_)))
}

async fn put_settings(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "nodes");
    let (_cfg, mut s) = edit(&app);
    if let Some(v) = b["on"].as_bool() {
        s.on = v;
    }
    if let Some(v) = b["version"].as_str() {
        let v = v.trim();
        // 3.85: only the pinned release is ever installed (servers refuse any other): nothing else is saved
        if !v.is_empty() && v != crate::release::XRAY_VERSION {
            return err(
                StatusCode::BAD_REQUEST,
                &format!(
                    "the Xray version is the pinned release {} (or empty)",
                    crate::release::XRAY_VERSION
                ),
            );
        }
        s.version = v.to_string();
    }
    if let Some(v) = b["block_private"].as_bool() {
        s.block_private = v;
    }
    if let Some(v) = b["block_bt"].as_bool() {
        s.block_bt = v;
    }
    if let Some(v) = b["log_level"].as_str() {
        if !["", "none", "error", "warning", "info", "debug"].contains(&v) {
            return err(
                StatusCode::BAD_REQUEST,
                "log level: none, error, warning, info or debug",
            );
        }
        s.log_level = v.to_string();
    }
    if let Some(v) = b["domain_strategy"].as_str() {
        if !["", "IPIfNonMatch", "IPOnDemand"].contains(&v) {
            return err(
                StatusCode::BAD_REQUEST,
                "domain strategy: IPIfNonMatch or IPOnDemand",
            );
        }
        s.domain_strategy = v.to_string();
    }
    if let Some(v) = b["dns"].as_str() {
        s.dns = csv(v).join(", ");
    }
    for (k, field) in [
        ("handshake", &mut s.handshake),
        ("conn_idle", &mut s.conn_idle),
        ("uplink_only", &mut s.uplink_only),
        ("downlink_only", &mut s.downlink_only),
    ] {
        if let Some(v) = b[k].as_u64() {
            if v > 3600 {
                return err(
                    StatusCode::BAD_REQUEST,
                    "connection times are 0 to 3600 seconds",
                );
            }
            *field = v as u32;
        }
    }
    for (k, field) in [
        ("ipv4", &mut s.ipv4),
        ("block_ads", &mut s.block_ads),
        ("block_ir", &mut s.block_ir),
        ("access_log", &mut s.access_log),
    ] {
        if let Some(v) = b[k].as_bool() {
            *field = v;
        }
    }
    if b["outs"].is_array() {
        let outs: Vec<XOut> = match serde_json::from_value::<Vec<XOut>>(b["outs"].clone()) {
            Ok(x) => x.into_iter().map(|o| unmasked_out(o, &s.outs)).collect(),
            Err(e) => return err(StatusCode::BAD_REQUEST, &e.to_string()),
        };
        let mut seen: Vec<String> = RESERVED_TAGS.iter().map(|x| x.to_string()).collect();
        for o in &outs {
            let t = o.tag.trim();
            if t.is_empty()
                || t.len() > 64
                || !t
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                return err(
                    StatusCode::BAD_REQUEST,
                    "an outbound tag is English letters, digits, - and _",
                );
            }
            // 3.85: the tags the server's own config uses (inbounds are "in-…") are not an outbound's
            if t.starts_with("in-") || seen.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                return err(
                    StatusCode::BAD_REQUEST,
                    &format!(
                        "the outbound tag {} is used twice (direct, block and api are taken)",
                        t
                    ),
                );
            }
            seen.push(t.to_string());
            if let Err(e) = out_json(o, s.ipv4) {
                return err(StatusCode::BAD_REQUEST, &e);
            }
        }
        s.outs = outs;
    }
    if b["rule_list"].is_array() {
        match serde_json::from_value::<Vec<XRule>>(b["rule_list"].clone()) {
            Ok(x) => s.rule_list = x,
            Err(e) => return err(StatusCode::BAD_REQUEST, &e.to_string()),
        }
    }
    if let Some(v) = b["default_out"].as_str() {
        s.default_out = v.trim().to_string();
    }
    for (k, field) in [("rules", &mut s.rules), ("outbounds", &mut s.outbounds)] {
        if let Some(v) = b[k].as_str() {
            if !json_array_ok(v) {
                return err(
                    StatusCode::BAD_REQUEST,
                    &format!("{}: a JSON array is expected", k),
                );
            }
            let v = unmasked_text(v.trim(), field);
            *field = v;
        }
    }
    save(&app, &s);
    Json(json!({ "ok": true })).into_response()
}

async fn put_server(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "nodes");
    let sid = b["server"].as_str().unwrap_or("").trim().to_string();
    if sid != "local" && !crate::agents::server_names(&app).contains_key(&sid) {
        return err(
            StatusCode::BAD_REQUEST,
            "pick a server (add it first with its one-line install command)",
        );
    }
    let role = crate::access::server_role(&app, &sid);
    if !role.allows("xray") {
        return err(StatusCode::CONFLICT, &role.refusal("xray"));
    }
    // 4.0: the address is the server's own main address (Servers); one sent along is still taken
    let address = b["address"]
        .as_str()
        .map(|a| a.trim().trim_matches('.').to_string())
        .unwrap_or_else(|| crate::agents::main_of(&app, &sid));
    let (_cfg, mut s) = edit(&app);
    let ssl = b["ssl"].as_bool().unwrap_or(false) && is_domain(&address);
    if b["ssl"].as_bool() == Some(true) && !address.is_empty() && !is_domain(&address) {
        return err(
            StatusCode::BAD_REQUEST,
            "SSL needs a domain (like de.example.com), not an IP",
        );
    }
    let address = if ssl {
        address.to_ascii_lowercase()
    } else {
        address
    };
    // the CDN domain is the server's own (`agents::cdn_of`): changed here too when the form sends it
    let cdn = match b.get("cdn") {
        Some(v) => match crate::agents::clean_cdn(v.as_str().unwrap_or(""), &[&address]) {
            Ok(d) => {
                crate::agents::set_cdn(&app, &sid, &d);
                d
            }
            Err(e) => return err(StatusCode::BAD_REQUEST, &e),
        },
        None => crate::agents::cdn_of(&app, &sid),
    };
    match s.servers.iter_mut().find(|x| x.server == sid) {
        Some(x) => {
            x.address = address.clone();
            x.ssl = ssl;
            x.cdn = cdn;
        }
        None => s.servers.push(XServer {
            server: sid.clone(),
            address: address.clone(),
            ssl,
            cdn,
        }),
    }
    save(&app, &s);
    Json(json!({ "ok": true })).into_response()
}

async fn del_server(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    let (_cfg, mut s) = edit(&app);
    if s.inbounds.iter().any(|ib| ib.server == id) {
        return err(
            StatusCode::BAD_REQUEST,
            "delete the inbounds of this server first",
        );
    }
    s.servers.retain(|x| x.server != id);
    save(&app, &s);
    let st = crate::agents::step(&app, &id, "xray", "");
    let rid = crate::agents::track("xray", &st.name.clone(), vec![st]);
    Json(json!({ "ok": true, "removal": rid })).into_response()
}

/// Xray on server `sid` from the server's own core switch: an Xray server entry with the address it
/// reports (nothing to type); one that is already there stays as it is. Switching Xray on for a server also
/// switches Xray itself on: with it off, the ticked server got nothing and its switch still showed on.
pub(crate) fn ensure_server(app: &App, sid: &str) {
    let (_cfg, mut s) = edit(app);
    let mut changed = !s.on;
    s.on = true;
    if !s.servers.iter().any(|x| x.server == sid) {
        s.servers.push(XServer {
            server: sid.to_string(),
            ..Default::default()
        });
        changed = true;
    }
    if changed {
        save(app, &s);
    }
}

/// Does Xray run on server `sid`: Xray is on, the server is one of its servers and its role runs Xray. Switched
/// on, it is installed and runs at once, before it has an inbound (an inbound added later only changes its
/// config); before, a server without an inbound and without a domain got no Xray at all.
pub(crate) fn runs_on(app: &App, sid: &str) -> bool {
    let s = settings(app);
    s.on && s.servers.iter().any(|x| x.server == sid)
        && crate::access::server_runs(app, sid, "xray")
}

/// The main address of server `sid` changed: Xray's links use it too. A server that took its certificate for the old
/// name (`ssl`) takes one for the new name when it is a domain
pub(crate) fn set_address(app: &App, sid: &str, address: &str) {
    let (_cfg, mut s) = edit(app);
    if let Some(x) = s.servers.iter_mut().find(|x| x.server == sid) {
        x.address = address.to_string();
        x.ssl = x.ssl && is_domain(address);
        save(app, &s);
    }
}

/// Server `sid` moved from domain `old` to `new`: its Xray address follows when it was the old name (its links
/// and its certificate then use the new one)
pub(crate) fn rename_address(app: &App, sid: &str, old: &str, new: &str) {
    let (_cfg, mut s) = edit(app);
    let mut changed = false;
    for x in s.servers.iter_mut().filter(|x| x.server == sid) {
        if x.address
            .trim()
            .trim_end_matches('.')
            .eq_ignore_ascii_case(old)
        {
            x.address = new.to_string();
            changed = true;
        }
    }
    if changed {
        save(app, &s);
    }
}

/// The servers Xray should run on now, each with its last report (Null = none yet)
pub fn watched(app: &App) -> Vec<(String, Value)> {
    let st = last_status().lock().unwrap_or_else(|e| e.into_inner());
    settings(app)
        .servers
        .iter()
        .filter(|x| runs_on(app, &x.server))
        .filter_map(|x| st.get(&x.server).map(|s| (x.server.clone(), s.1.clone())))
        .collect()
}

/// Is `sid` one of the Xray servers?
pub(crate) fn has_server(app: &App, sid: &str) -> bool {
    settings(app).servers.iter().any(|x| x.server == sid)
}

/// The server was removed from the panel: its Xray inbounds and its Xray entry go (its agent removes
/// Xray and closes the inbound ports).
pub(crate) fn forget_server(app: &App, id: &str) {
    let (_cfg, mut s) = edit(app);
    let (a, b) = (s.inbounds.len(), s.servers.len());
    s.inbounds.retain(|ib| ib.server != id);
    s.servers.retain(|x| x.server != id);
    if s.inbounds.len() != a || s.servers.len() != b {
        save(app, &s);
    }
}

/// A PEM certificate chain and its private key that rustls takes as a server identity
fn check_pem_pair(cert: &str, key: &str) -> Result<(), String> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    if cert.trim().is_empty() || key.trim().is_empty() {
        return Err("no certificate yet".into());
    }
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert.as_bytes())
        .filter_map(|c| c.ok())
        .collect();
    if certs.is_empty() {
        return Err("no certificate in the PEM".into());
    }
    let key = PrivateKeyDer::from_pem_slice(key.as_bytes())
        .map_err(|e| format!("private key: {:?}", e))?;
    rustls::ServerConfig::builder_with_provider(crate::util::tls_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// `base`, or `base-2`, `base-3` … so no two inbounds (other than `id` itself) share a name
fn unique_remark(list: &[Inbound], id: &str, base: &str) -> String {
    let taken = |n: &str| {
        list.iter()
            .any(|x| x.id != id && x.remark.eq_ignore_ascii_case(n))
    };
    if !taken(base) {
        return base.to_string();
    }
    (2..1000)
        .map(|i| format!("{}-{}", base, i))
        .find(|n| !taken(n))
        .unwrap_or_else(|| format!("{}-{}", base, rand_token(4)))
}

async fn put_inbound(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "nodes");
    // a new REALITY target on a shared CDN makes the server everybody's free relay: refused. One that cannot be looked
    // at from here (no DNS answer) is left to `watch_targets`; an inbound saved with the target it had is not stopped
    // here (it is shown as a problem until the target is changed)
    if b["security"] == "reality" {
        let target = b["dest"].as_str().unwrap_or("").trim().to_string();
        let same = settings(&app)
            .inbounds
            .iter()
            .any(|x| Some(x.id.as_str()) == b["id"].as_str() && x.dest.trim() == target);
        if !target.is_empty() && !same {
            if let Ok(Some(cdn)) = shared_cdn(&target).await {
                return err(StatusCode::BAD_REQUEST, &relay_error(cdn));
            }
        }
    }
    let (_cfg, mut s) = edit(&app);
    let id = b["id"].as_str().unwrap_or("").trim().to_string();
    let old = s
        .inbounds
        .iter()
        .find(|x| x.id == id && !id.is_empty())
        .cloned();
    let mut ib: Inbound = match serde_json::from_value(b.clone()) {
        Ok(x) => x,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e.to_string()),
    };
    // secrets the listing hid ("set") or the form left empty keep their saved value
    if let Some(o) = &old {
        if ib.key.is_empty() || ib.key == "set" {
            ib.key = o.key.clone();
        }
        if ib.private.is_empty() || ib.private == "set" {
            ib.private = o.private.clone();
        }
        if ib.ss_key.is_empty() {
            ib.ss_key = o.ss_key.clone();
        }
        // the pair stays while the option is on (and off): turning it on again gives the same links
        ib.enc_private = o.enc_private.clone();
        ib.enc_public = o.enc_public.clone();
    } else {
        ib.enc_private.clear();
        ib.enc_public.clear();
    }
    // 3.85: the id as it was looked up (trimmed), or a new one
    ib.id = id;
    if ib.id.is_empty() || old.is_none() {
        ib.id = rand_token(6).to_lowercase();
    }
    if !["vless", "vmess", "trojan", "shadowsocks"].contains(&ib.protocol.as_str()) {
        return err(
            StatusCode::BAD_REQUEST,
            "protocol: vless, vmess, trojan or shadowsocks",
        );
    }
    if ib.network.is_empty() {
        ib.network = "tcp".into();
    }
    if !["tcp", "ws", "grpc", "httpupgrade", "xhttp", "kcp"].contains(&ib.network.as_str()) {
        return err(
            StatusCode::BAD_REQUEST,
            "transport: tcp, ws, grpc, httpupgrade, xhttp or kcp",
        );
    }
    if ib.security.is_empty() {
        ib.security = "none".into();
    }
    if !["none", "tls", "reality"].contains(&ib.security.as_str()) {
        return err(StatusCode::BAD_REQUEST, "security: none, tls or reality");
    }
    if ib.protocol == "shadowsocks" {
        // 3.85: an ss:// link has no transport: Shadowsocks is plain TCP (and UDP) or its links do not work
        ib.security = "none".into();
        ib.network = "tcp".into();
        ib.header.clear();
        if ib.ss_method.is_empty() {
            ib.ss_method = "2022-blake3-aes-128-gcm".into();
        }
        if ![
            "2022-blake3-aes-128-gcm",
            "2022-blake3-aes-256-gcm",
            "2022-blake3-chacha20-poly1305",
            "aes-256-gcm",
            "aes-128-gcm",
            "chacha20-ietf-poly1305",
        ]
        .contains(&ib.ss_method.as_str())
        {
            return err(StatusCode::BAD_REQUEST, "unknown shadowsocks method");
        }
        let need = ss_key_len(&ib.ss_method);
        let bad = crate::util::b64decode(&ib.ss_key)
            .map(|k| k.len() != need)
            .unwrap_or(true);
        if is_2022(&ib.ss_method) && bad {
            let k: Vec<u8> = (0..need).map(|_| rand::random::<u8>()).collect();
            ib.ss_key = b64_std(&k);
        }
    }
    // 3.71: Vision exists only for VLESS over TCP with TLS / REALITY: any other inbound keeps no flow (and no badge)
    if !(ib.protocol == "vless" && ib.network == "tcp" && ib.security != "none") {
        ib.flow.clear();
    }
    // 3.85: the values that go into links as they are: only what Xray knows
    if let Err(e) = check_link_values(&ib) {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    // 3.71: an inbound's name is unique: empty gets PROTOCOL-TRANSPORT, a name already used gets -2, -3 …
    let base = if ib.remark.trim().is_empty() {
        format!(
            "{}-{}",
            ib.protocol.to_uppercase(),
            ib.network.to_uppercase()
        )
    } else {
        ib.remark.trim().to_string()
    };
    ib.remark = unique_remark(&s.inbounds, &ib.id, &base);
    if ib.security == "reality" {
        if ib.protocol != "vless" && ib.protocol != "trojan" {
            return err(
                StatusCode::BAD_REQUEST,
                "REALITY works with VLESS (and Trojan)",
            );
        }
        if !["tcp", "grpc", "xhttp"].contains(&ib.network.as_str()) {
            return err(
                StatusCode::BAD_REQUEST,
                "REALITY works over TCP, gRPC or XHTTP",
            );
        }
        if ib.dest.trim().is_empty() || list(&ib.names).is_empty() {
            return err(
                StatusCode::BAD_REQUEST,
                "REALITY needs a target (like www.microsoft.com:443) and its server names",
            );
        }
        if ib.private.is_empty() || ib.public.is_empty() {
            let (p, q) = reality_keys();
            ib.private = p;
            ib.public = q;
        }
        let key32 = |k: &str| b64_any(k).is_some_and(|b| b.len() == 32);
        if !key32(&ib.private) || !key32(&ib.public) {
            return err(
                StatusCode::BAD_REQUEST,
                "the REALITY keys are 32-byte base64 keys (leave both empty for new ones)",
            );
        }
        if list(&ib.short_ids).is_empty() {
            ib.short_ids = hex::encode(rand::random::<[u8; 8]>());
        }
    }
    if ib.protocol != "vless" {
        ib.vless_enc.clear();
    }
    if !ib.vless_enc.is_empty() {
        if !ENC_MODES.contains(&ib.vless_enc.as_str()) {
            return err(
                StatusCode::BAD_REQUEST,
                "VLESS encryption: native, xorpub or random",
            );
        }
        // Xray refuses the two together: a fallback gets the bytes as they are
        if ib.network == "tcp" && ib.fallbacks.iter().any(|f| !f.dest.trim().is_empty()) {
            return err(
                StatusCode::BAD_REQUEST,
                "VLESS encryption does not work with fallbacks: remove them, or turn it off",
            );
        }
        if ib.enc_private.is_empty() || ib.enc_public.is_empty() {
            (ib.enc_private, ib.enc_public) = reality_keys();
        }
    }
    if ib.security != "tls" {
        ib.acme = false;
        // the fragment splits a TLS ClientHello: nothing to split without TLS (REALITY keeps its own)
        ib.fragment = false;
    }
    if ib.acme {
        // empty SNI = the domain of the server (its certificate is shared)
        let d = if ib.sni.trim().is_empty() {
            server_domain(&s, &ib.server)
        } else {
            ib.sni.trim().trim_matches('.').to_ascii_lowercase()
        };
        if !is_domain(&d) || d.len() > 253 {
            return err(StatusCode::BAD_REQUEST, "automatic SSL: give the server its domain (Xray › Servers › Edit) or write the domain in SNI (like de.example.com)");
        }
        ib.sni = d;
        ib.cert.clear();
        ib.key.clear();
        ib.cert_file.clear();
        ib.key_file.clear();
    } else if ib.security == "tls" && !ib.cert_file.trim().is_empty() {
        if !ib.cert_file.trim().starts_with('/') || !ib.key_file.trim().starts_with('/') {
            return err(StatusCode::BAD_REQUEST, "certificate and key files are full paths on the server, like /etc/letsencrypt/live/x/fullchain.pem");
        }
    } else if ib.security == "tls" {
        if let Err(e) = check_pem_pair(&ib.cert, &ib.key) {
            return err(StatusCode::BAD_REQUEST, &format!("TLS certificate: {}", e));
        }
    }
    if ib.port == 0 {
        return err(StatusCode::BAD_REQUEST, "the port is required");
    }
    ib.listen = ib.listen.trim().to_string();
    if !ib.listen.is_empty() && ib.listen.parse::<std::net::IpAddr>().is_err() {
        return err(
            StatusCode::BAD_REQUEST,
            "the listen address is an IP (empty = every address)",
        );
    }
    if !["", "1.0", "1.1", "1.2", "1.3"].contains(&ib.tls_min.as_str()) {
        return err(
            StatusCode::BAD_REQUEST,
            "lowest TLS version: 1.0, 1.1, 1.2 or 1.3",
        );
    }
    ib.min_client = ib.min_client.trim().to_string();
    let ver_ok = |v: &str| {
        let p: Vec<&str> = v.split('.').collect();
        p.len() <= 3 && p.iter().all(|x| x.parse::<u8>().is_ok())
    };
    if !ib.min_client.is_empty() && !ver_ok(&ib.min_client) {
        return err(
            StatusCode::BAD_REQUEST,
            "the oldest client version looks like 1.8.0 (empty = any)",
        );
    }
    if ib.user_timeout > 0 && !(1_000..=600_000).contains(&ib.user_timeout) {
        return err(
            StatusCode::BAD_REQUEST,
            "the unanswered-data limit is 1000 to 600000 ms (0 = the system's own)",
        );
    }
    ib.sniff_dest
        .retain(|d| ["http", "tls", "quic", "fakedns"].contains(&d.as_str()));
    if ib.total_gb < 0.0 || !ib.total_gb.is_finite() {
        ib.total_gb = 0.0;
    }
    ib.fallbacks.retain(|f| !f.dest.trim().is_empty());
    if ib.xver > 2 || ib.fallbacks.iter().any(|f| f.xver > 2) {
        return err(StatusCode::BAD_REQUEST, "xver is 0, 1 or 2");
    }
    if !ib.x_padding.trim().is_empty() {
        let ok = ib
            .x_padding
            .trim()
            .split('-')
            .all(|x| x.parse::<u32>().is_ok())
            && ib.x_padding.trim().split('-').count() <= 2;
        if !ok {
            return err(
                StatusCode::BAD_REQUEST,
                "XHTTP padding is a number or a range like 100-1000",
            );
        }
    }
    if !s.servers.iter().any(|x| x.server == ib.server) {
        return err(StatusCode::BAD_REQUEST, "pick one of the Xray servers");
    }
    let role = crate::access::server_role(&app, &ib.server);
    if !role.allows("xray") {
        return err(StatusCode::CONFLICT, &role.refusal("xray"));
    }
    if let Err(e) = check_cdn_address(&s, &mut ib) {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    if ib.port == super::API_PORT
        || s.inbounds
            .iter()
            .any(|o| o.id != ib.id && o.server == ib.server && o.port == ib.port)
    {
        return err(
            StatusCode::BAD_REQUEST,
            "this port is already used on that server",
        );
    }
    // a tunnel's port, also while the tunnel is off: it would find its port taken when it is switched on
    let (tcp, udp) = ib_sockets(&ib);
    let holds = crate::ports::book(&app);
    let not_tunnel = |h: &crate::ports::Hold| h.kind != crate::ports::Kind::Tunnel;
    if let Some(h) = [(false, tcp), (true, udp)]
        .into_iter()
        .filter(|x| x.1)
        .find_map(|(u, _)| crate::ports::holder(&holds, &ib.server, ib.port, u, not_tunnel))
    {
        return err(StatusCode::CONFLICT, &crate::ports::refusal(h));
    }
    if ib.enabled {
        let mine = s
            .inbounds
            .iter()
            .any(|o| o.id == ib.id && o.server == ib.server && o.port == ib.port && o.enabled);
        if !mine {
            // 3.85: mKCP listens on UDP, Shadowsocks on both: the UDP port was never checked
            for u in [false, true]
                .into_iter()
                .filter(|u| if *u { udp } else { tcp })
            {
                if let Some(e) =
                    crate::agents::port_busy(&app, &ib.server, ib.port, u, &["kanki-xray.service"])
                {
                    return err(StatusCode::CONFLICT, &e);
                }
            }
        }
    }
    if ib.path.is_empty() && ["ws", "httpupgrade", "xhttp"].contains(&ib.network.as_str()) {
        ib.path = format!("/{}", rand_token(8).to_lowercase());
    }
    if ib.network == "grpc" && ib.service.is_empty() {
        ib.service = rand_token(8).to_lowercase();
    }
    match s.inbounds.iter_mut().find(|o| o.id == ib.id) {
        Some(o) => *o = ib.clone(),
        None => s.inbounds.push(ib.clone()),
    }
    save(&app, &s);
    Json(json!({ "ok": true, "id": ib.id })).into_response()
}

async fn del_inbound(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    let (_cfg, mut s) = edit(&app);
    s.inbounds.retain(|x| x.id != id);
    save(&app, &s);
    Json(json!({ "ok": true })).into_response()
}

async fn reset_inbound(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    let _one = ibt_lock();
    let mut t = ib_traffic(&app);
    t.remove(&id);
    app.db
        .set("xray_ibt", &serde_json::to_string(&t).unwrap_or_default());
    Json(json!({ "ok": true })).into_response()
}

/// A copy of an inbound on the next free port, switched off until the admin checks it.
async fn clone_inbound(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    let (_cfg, mut s) = edit(&app);
    let Some(mut ib) = s.inbounds.iter().find(|x| x.id == id).cloned() else {
        return err(StatusCode::NOT_FOUND, "no such inbound");
    };
    let taken = [super::API_PORT];
    let mut port = ib.port;
    loop {
        port = if port >= 65000 { 10000 } else { port + 1 };
        if !taken.contains(&port)
            && !s
                .inbounds
                .iter()
                .any(|o| o.server == ib.server && o.port == port)
        {
            break;
        }
    }
    ib.id = rand_token(6).to_lowercase();
    ib.port = port;
    ib.enabled = false;
    ib.remark = unique_remark(&s.inbounds, &ib.id, format!("{} copy", ib.remark).trim());
    s.inbounds.push(ib.clone());
    save(&app, &s);
    Json(json!({ "ok": true, "id": ib.id })).into_response()
}

/// The users of an inbound with their links, traffic and whether they are online.
async fn inbound_clients(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    let s = settings(&app);
    let Some(ib) = s.inbounds.iter().find(|x| x.id == id) else {
        return err(StatusCode::NOT_FOUND, "no such inbound");
    };
    let online: Vec<i64> = last_status()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .flat_map(|(_, v)| v["online"].as_array().cloned().unwrap_or_default())
        .filter_map(|x| x.as_i64())
        .collect();
    let node = node_beside(&app, &ib.server);
    let list: Vec<Value> = app
        .db
        .users()
        .iter()
        .filter(|u| {
            u.has_proto("xray")
                && (ib.only.is_empty() || ib.only.contains(&u.id))
                && on_server(node.as_ref(), u)
        })
        .map(|u| {
            json!({
                "id": u.id, "name": u.username, "active": u.active(), "online": online.contains(&u.id), "used": u.used_bytes, "limit_gb": u.limit_gb,
                "expires": u.expires_at, "link": link(&app, &s, ib, u).unwrap_or_default(),
                "cdn_link": link_cdn(&s, ib, u).map(|x| x.1).unwrap_or_default(),
            })
        })
        .collect();
    Json(json!({ "clients": list })).into_response()
}

async fn inbound_preview(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    let s = settings(&app);
    let Some(ib) = s.inbounds.iter().find(|x| x.id == id) else {
        return err(StatusCode::NOT_FOUND, "no such inbound");
    };
    let mut v = inbound_json(ib, &users_on(&app, &ib.server));
    mask_private(&mut v);
    Json(v).into_response()
}

/// 3.69: a preview never carries a private key (REALITY `privateKey`, an inline TLS `key`, a WireGuard
/// `secretKey`): the server gets them through its signed sync, the admin's browser does not need them
const MASK: &str = "••••";

pub(crate) fn mask_private(v: &mut Value) {
    match v {
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                let filled = x.as_str().is_some_and(|s| !s.is_empty())
                    || x.as_array().is_some_and(|a| !a.is_empty());
                let secret = (matches!(k.as_str(), "privateKey" | "secretKey" | "key") && filled)
                    || (k == "decryption" && x.as_str().is_some_and(|s| s.contains('.')));
                if secret {
                    *x = json!(MASK);
                } else {
                    mask_private(x);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(mask_private),
        _ => {}
    }
}

/// 3.85: the secrets `mask_private` hid come back from what was saved (the admin's form sends the mask back)
fn unmask(new: &mut Value, old: &Value) {
    match (new, old) {
        (Value::Object(n), Value::Object(o)) => {
            for (k, x) in n.iter_mut() {
                if x.as_str() == Some(MASK) {
                    if let Some(was) = o.get(k) {
                        *x = was.clone();
                    }
                } else if let Some(was) = o.get(k) {
                    unmask(x, was);
                }
            }
        }
        (Value::Array(n), Value::Array(o)) => n
            .iter_mut()
            .zip(o.iter())
            .for_each(|(x, was)| unmask(x, was)),
        _ => {}
    }
}

/// A JSON text with its secrets masked (as it was when it is not JSON)
fn masked_text(t: &str) -> String {
    match serde_json::from_str::<Value>(t) {
        Ok(mut v) => {
            mask_private(&mut v);
            v.to_string()
        }
        Err(_) => t.to_string(),
    }
}

/// A JSON text sent back with masks, with the saved secrets put back
fn unmasked_text(new: &str, old: &str) -> String {
    match (
        serde_json::from_str::<Value>(new),
        serde_json::from_str::<Value>(old),
    ) {
        (Ok(mut n), Ok(o)) if new.contains(MASK) => {
            unmask(&mut n, &o);
            n.to_string()
        }
        _ => new.to_string(),
    }
}

/// An outbound as the admin's browser sees it: its password and the keys of its JSON masked
fn masked_out(o: &XOut) -> XOut {
    let mut x = o.clone();
    if !x.pass.is_empty() {
        x.pass = MASK.into();
    }
    x.json = masked_text(&x.json);
    x
}

/// An outbound from the admin's form, with the secrets of the saved one of that tag put back
fn unmasked_out(mut o: XOut, saved: &[XOut]) -> XOut {
    if let Some(old) = saved.iter().find(|x| x.tag == o.tag) {
        if o.pass == MASK {
            o.pass = old.pass.clone();
        }
        o.json = unmasked_text(&o.json, &old.json);
    }
    o
}

/// The share link and the full client config of one inbound for one user (the admin's preview: the
/// inbound may be stopped; the user must have Xray)
async fn inbound_client_config(
    State(app): St,
    h: HeaderMap,
    Path((id, uid)): Path<(String, i64)>,
) -> Response {
    guard!(app, h, "nodes");
    let s = settings(&app);
    let Some(ib) = s.inbounds.iter().find(|x| x.id == id) else {
        return err(StatusCode::NOT_FOUND, "no such inbound");
    };
    let Some(u) = app.db.user(uid) else {
        return err(StatusCode::NOT_FOUND, "no such user");
    };
    if !u.has_proto("xray") {
        return err(StatusCode::BAD_REQUEST, "this user does not have Xray");
    }
    let Some(l) = link(&app, &s, ib, &u) else {
        return err(
            StatusCode::CONFLICT,
            "this inbound's server has no address yet",
        );
    };
    let name = if ib.remark.is_empty() {
        format!("{}-{}", ib.protocol, u.username)
    } else {
        format!("{}-{}", ib.remark, u.username)
    };
    match client_config(&app, &name, &l) {
        Ok(c) => Json(json!({ "link": l, "config": c })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// Build one outbound without saving it (the form shows what Xray will get).
async fn check_out(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "nodes");
    let o: XOut = match serde_json::from_value(b) {
        Ok(x) => x,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e.to_string()),
    };
    let s = settings(&app);
    match out_json(&unmasked_out(o, &s.outs), s.ipv4) {
        Ok(mut v) => {
            mask_private(&mut v);
            Json(v).into_response()
        }
        Err(e) => err(StatusCode::BAD_REQUEST, &e),
    }
}

async fn new_keys(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    let (p, q) = reality_keys();
    // short ids of every length Xray takes (2 to 16 hex digits), and a client UUID
    let short_ids: Vec<String> = [1usize, 2, 4, 8]
        .iter()
        .map(|n| hex::encode((0..*n).map(|_| rand::random::<u8>()).collect::<Vec<u8>>()))
        .collect();
    Json(json!({ "private": p, "public": q, "short_id": short_ids[3], "short_ids": short_ids, "uuid": user_uuid(&rand_token(24)) })).into_response()
}

async fn preview(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    // what the server really gets (no stopped inbounds, certificates filled in)
    let s = runnable(&app);
    let mut v = build_config(&s, &id, &users_on(&app, &id));
    mask_private(&mut v);
    Json(v).into_response()
}

pub const XRAYBIN_PATH: &str = "/tunnel/xraybin";

/// An agent that cannot reach GitHub gets the Xray-core release zip through the panel. 3.69: a signed request (or
/// the body token until that server signed one), and only the pinned release (`release::XRAY_VERSION`), checked
/// against its SHA-256 before it is kept or handed out.
async fn agent_xraybin(State(app): St, h: HeaderMap, raw: axum::body::Bytes) -> Response {
    let Ok(b) = serde_json::from_slice::<Value>(&raw) else {
        return err(StatusCode::BAD_REQUEST, "send JSON");
    };
    let s = match crate::agents::agent_dl_auth(&app, &h, XRAYBIN_PATH, &raw, &b) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let zip = b["zip"].as_str().unwrap_or("");
    let Some(want) = crate::release::xray_sha256(zip) else {
        return err(StatusCode::BAD_REQUEST, "unknown file");
    };
    let version = b["version"].as_str().unwrap_or("");
    if !version.is_empty() && version != crate::release::XRAY_VERSION {
        return err(
            StatusCode::CONFLICT,
            &format!(
                "only the pinned Xray-core {} is handed out",
                crate::release::XRAY_VERSION
            ),
        );
    }
    let cache = format!(
        "/var/lib/kanki/xraybin/{}-{}",
        crate::release::XRAY_VERSION,
        zip
    );
    let cached = || async {
        match tokio::fs::read(&cache).await {
            Ok(b) if crate::release::matches(&b, want) => Some(b),
            _ => None,
        }
    };
    let bytes = match cached().await {
        Some(b) => b,
        None => {
            static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
            let _g = LOCK.lock().await;
            match cached().await {
                Some(b) => b,
                None => {
                    let http = match reqwest::Client::builder()
                        .timeout(std::time::Duration::from_secs(300))
                        .build()
                    {
                        Ok(h) => h,
                        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
                    };
                    let got = match http
                        .get(super::release_url(crate::release::XRAY_VERSION, zip))
                        .send()
                        .await
                    {
                        Ok(r) if r.status().is_success() => r.bytes().await.ok(),
                        _ => None,
                    };
                    let Some(got) = got.filter(|b| crate::release::matches(b, want)) else {
                        return err(
                            StatusCode::BAD_GATEWAY,
                            "the panel could not download the pinned Xray-core release",
                        );
                    };
                    // 3.85: written whole or not at all (a temp file renamed over), off the async threads
                    let (path, data) = (cache.clone(), got.clone());
                    let saved = tokio::task::spawn_blocking(move || {
                        std::fs::create_dir_all("/var/lib/kanki/xraybin")
                            .and_then(|_| crate::util::write_private_bytes(&path, &data))
                    })
                    .await;
                    match saved {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => eprintln!("xray: {}: {}", cache, e),
                        Err(e) => eprintln!("xray: {}: the write task failed: {}", cache, e),
                    }
                    got.to_vec()
                }
            }
        }
    };
    crate::agents::signed_answer(
        &s.token,
        &h,
        StatusCode::OK,
        &[("x-sha256", want.to_string())],
        bytes,
    )
}

#[cfg(test)]
mod reality_tests {
    use super::{split_target, REALITY_TARGETS};

    #[test]
    fn targets_are_host_and_port() {
        assert_eq!(
            split_target("www.apple.com:443").unwrap(),
            ("www.apple.com".to_string(), 443)
        );
        assert_eq!(
            split_target("divar.ir").unwrap(),
            ("divar.ir".to_string(), 443)
        );
        assert!(
            split_target(":443").is_err()
                && split_target("a:b").is_err()
                && split_target("").is_err()
        );
        for t in REALITY_TARGETS {
            assert!(split_target(t).is_ok(), "{}", t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3.85: the server resolves names no domain rule caught, so a domain that points at 127.0.0.1, a private
    /// network or an IPv4-mapped IPv6 address meets the block rules; an AsIs saved before counts as IPIfNonMatch
    #[test]
    fn a_domain_pointing_at_a_private_address_is_checked_by_the_ip_rules() {
        for (set, want) in [
            ("", "IPIfNonMatch"),
            ("AsIs", "IPIfNonMatch"),
            ("IPIfNonMatch", "IPIfNonMatch"),
            ("IPOnDemand", "IPOnDemand"),
        ] {
            let s = XraySettings {
                domain_strategy: set.into(),
                ..Default::default()
            };
            let c = build_config(&s, "local", &[]);
            assert_eq!(c["routing"]["domainStrategy"], want, "{}", set);
            let blocked: Vec<String> = c["routing"]["rules"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["outboundTag"] == "block")
                .flat_map(|r| r["ip"].as_array().cloned().unwrap_or_default())
                .filter_map(|x| x.as_str().map(String::from))
                .collect();
            assert!(
                !blocked.iter().any(|b| b.starts_with("::ffff:")),
                "an IPv4-mapped network blocks every IPv4 address in Xray"
            );
            for net in [
                "127.0.0.0/8",
                "169.254.0.0/16",
                "::/128",
                "64:ff9b::/96",
                "fe80::/10",
            ] {
                assert!(blocked.iter().any(|b| b == net), "{} not blocked", net);
            }
        }
    }

    #[test]
    fn a_connection_through_the_iran_tunnel_is_online_and_counted() {
        let sid = "test-tunnel-count";
        let t = crate::util::now();
        // user 7 connects directly (Xray lists its address); user 9 comes through the tunnel (127.0.0.1: not listed)
        let st = |a: u64, b: u64| json!({ "run": "r1", "users": { "7": [a], "9": [b] }, "online_ips": { "7": ["5.120.1.1"] } });
        last_status()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(sid.to_string(), (t, st(0, 0)));
        for (k, at) in [(0u64, t - 40), (1, t - 20), (2, t)] {
            note_traffic(sid, &st(1000 * k, 5000 * k), at);
        }
        note_ips(sid, &st(0, 0), t - 15);
        note_ips(sid, &st(0, 0), t);
        let (units, eps, _) = live_units(t);
        let node = format!("x:{}", sid);
        let mut mine: Vec<(i64, i64)> = units
            .iter()
            .filter(|u| u.1 == node)
            .map(|u| (u.0, u.3))
            .collect();
        mine.sort();
        // both are one connection; the direct one is not counted twice
        assert_eq!(mine, vec![(7, 1), (9, 1)]);
        // only a real address can be dropped by the limit: the tunnel connection has none to give
        assert_eq!(
            eps.get(&(7, node.clone(), "xray".to_string())),
            Some(&vec!["5.120.1.1".to_string()])
        );
        assert!(!eps.contains_key(&(9, node.clone(), "xray".to_string())));
        // 3.85: the next report is late (15 s round plus a slow deploy): the device still counts until it is
        let (units, _, _) = live_units(t + 30);
        assert!(units.iter().any(|u| u.1 == node && u.0 == 7 && u.3 == 1));
        // a tunnel user whose traffic stopped is offline again
        let (units, _, _) = live_units(t + 70);
        assert!(!units.iter().any(|u| u.1 == node && u.0 == 9));
        last_status()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(sid);
    }

    #[test]
    fn uuids_are_stable_and_valid() {
        let a = user_uuid("1234567890");
        assert_eq!(a, user_uuid("1234567890"));
        assert_ne!(a, user_uuid("1234567891"));
        let p: Vec<&str> = a.split('-').collect();
        assert_eq!(
            p.iter().map(|x| x.len()).collect::<Vec<_>>(),
            vec![8, 4, 4, 4, 12]
        );
        assert!(p[2].starts_with('4'));
        assert!("89ab".contains(&p[3][..1]));
    }

    #[test]
    fn reality_keys_match() {
        let (p, q) = reality_keys();
        assert_eq!((p.len(), q.len()), (43, 43));
        let k: [u8; 32] =
            crate::util::b64decode(&format!("{}=", p.replace('-', "+").replace('_', "/")))
                .unwrap()
                .try_into()
                .unwrap();
        let pubk = x25519_dalek::x25519(k, x25519_dalek::X25519_BASEPOINT_BYTES);
        assert_eq!(b64_url(&pubk), q);
    }

    #[test]
    fn links_turn_back_into_outbounds() {
        let u = User {
            id: 3,
            username: "ali".into(),
            code: "99887766".into(),
            enabled: true,
            protocols: "xray".into(),
            ..emit::test_user()
        };
        let (p, q) = reality_keys();
        let ib = Inbound {
            id: "a".into(),
            protocol: "vless".into(),
            port: 443,
            network: "tcp".into(),
            security: "reality".into(),
            flow: "xtls-rprx-vision".into(),
            dest: "www.microsoft.com:443".into(),
            names: "www.microsoft.com".into(),
            private: p,
            public: q.clone(),
            short_ids: "abcd".into(),
            ..Default::default()
        };
        let s = XraySettings::default();
        let l = link_with(&s, &ib, &u, "1.2.3.4").unwrap();
        let o = link_outbound(&l).unwrap();
        assert_eq!(o["protocol"], "vless");
        assert_eq!(o["settings"]["vnext"][0]["address"], "1.2.3.4");
        assert_eq!(o["settings"]["vnext"][0]["port"], 443);
        assert_eq!(
            o["settings"]["vnext"][0]["users"][0]["id"],
            crate::creds::xray_uuid(&u)
        );
        assert_eq!(
            o["settings"]["vnext"][0]["users"][0]["flow"],
            "xtls-rprx-vision"
        );
        assert_eq!(o["streamSettings"]["realitySettings"]["publicKey"], q);
        assert_eq!(o["streamSettings"]["realitySettings"]["shortId"], "abcd");
        let vm = Inbound {
            id: "b".into(),
            protocol: "vmess".into(),
            port: 8080,
            network: "ws".into(),
            security: "none".into(),
            path: "/x y".into(),
            host: "h.example".into(),
            ..Default::default()
        };
        let o = link_outbound(&link_with(&s, &vm, &u, "5.6.7.8").unwrap()).unwrap();
        assert_eq!(o["settings"]["vnext"][0]["port"], 8080);
        assert_eq!(o["streamSettings"]["wsSettings"]["path"], "/x y");
        let ss = Inbound {
            id: "c".into(),
            protocol: "shadowsocks".into(),
            port: 9000,
            ss_method: "2022-blake3-aes-128-gcm".into(),
            ss_key: b64_std(&[1u8; 16]),
            ..Default::default()
        };
        let o = link_outbound(&link_with(&s, &ss, &u, "[2001:db8::1]").unwrap()).unwrap();
        assert_eq!(
            o["settings"]["servers"][0]["method"],
            "2022-blake3-aes-128-gcm"
        );
        assert_eq!(o["settings"]["servers"][0]["address"], "2001:db8::1");
        assert!(link_outbound("http://example.com").is_err());
        assert!(link_outbound("vless://11111111-2222-4333-8444-555555555555@1.2.3.4:443?type=tcp&security=reality&pbk=abc#x").is_err());
    }

    #[test]
    fn grpc_vmess_and_odd_links_keep_what_they_say() {
        let u = User {
            id: 4,
            username: "gr".into(),
            code: "11223344".into(),
            enabled: true,
            protocols: "xray".into(),
            ..emit::test_user()
        };
        let s = XraySettings::default();
        // gRPC keeps its multi mode and authority, in VLESS and VMess links alike; VMess keeps its ALPN
        for proto in ["vless", "vmess"] {
            let ib = Inbound {
                id: "g".into(),
                protocol: proto.into(),
                port: 2096,
                network: "grpc".into(),
                security: "tls".into(),
                sni: "g.example.com".into(),
                service: "svc".into(),
                multi_mode: true,
                authority: "auth.example.com".into(),
                alpn: "h2".into(),
                ..Default::default()
            };
            let o = link_outbound(&link_with(&s, &ib, &u, "1.2.3.4").unwrap()).unwrap();
            let g = &o["streamSettings"]["grpcSettings"];
            assert_eq!(
                (
                    g["serviceName"].as_str(),
                    g["multiMode"].as_bool(),
                    g["authority"].as_str()
                ),
                (Some("svc"), Some(true), Some("auth.example.com")),
                "{}",
                proto
            );
            assert_eq!(
                o["streamSettings"]["tlsSettings"]["alpn"],
                json!(["h2"]),
                "{}",
                proto
            );
            assert!(o["streamSettings"]["tcpSettings"].is_null());
        }
        // an '@' in the query is not the end of the user part
        let o = link_outbound("trojan://pa%40ss@5.6.7.8:443?type=ws&path=%2Fa%40b&security=tls#n")
            .unwrap();
        assert_eq!(
            (
                o["settings"]["servers"][0]["password"].as_str(),
                o["settings"]["servers"][0]["address"].as_str()
            ),
            (Some("pa@ss"), Some("5.6.7.8"))
        );
        assert_eq!(o["streamSettings"]["wsSettings"]["path"], "/a@b");
        // the old whole-base64 Shadowsocks form
        let old = format!("ss://{}#x", b64_std(b"aes-128-gcm:pw@9.9.9.9:8388"));
        assert_eq!(
            link_outbound(&old).unwrap()["settings"]["servers"][0]["port"],
            8388
        );
        for bad in [
            "ss://YWVzLTEyOC1nY206cHc@9.9.9.9:8388/?plugin=obfs-local%3Bobfs%3Dhttp",
            "vless://@1.2.3.4:443?type=tcp",
            "vless://id@:443?type=tcp",
            "vless://id@1.2.3.4:0?type=tcp",
            "vless://id@1.2.3.4:443?type=quic",
            "vless://id@1.2.3.4:443?security=xtls",
        ] {
            assert!(link_outbound(bad).is_err(), "{}", bad);
        }
        assert!(
            link_outbound(&format!("vless://id@1.2.3.4:443?path={}", "a".repeat(9000))).is_err()
        );
    }

    #[test]
    fn the_browser_never_gets_an_outbound_secret_and_saving_keeps_them() {
        let wg = r#"{"protocol":"wireguard","settings":{"secretKey":"S3CRET","peers":[{"publicKey":"PUB"}]}}"#;
        let saved = vec![
            XOut {
                tag: "w".into(),
                kind: "json".into(),
                json: wg.into(),
                ..Default::default()
            },
            XOut {
                tag: "p".into(),
                kind: "socks".into(),
                pass: "pw".into(),
                ..Default::default()
            },
        ];
        let shown: Vec<XOut> = saved.iter().map(masked_out).collect();
        assert!(!shown[0].json.contains("S3CRET") && shown[0].json.contains("PUB"));
        assert_eq!(shown[1].pass, MASK);
        // sent back unchanged: the saved secrets come back
        let back: Vec<XOut> = shown.into_iter().map(|o| unmasked_out(o, &saved)).collect();
        assert_eq!(
            serde_json::from_str::<Value>(&back[0].json).unwrap(),
            serde_json::from_str::<Value>(wg).unwrap()
        );
        assert_eq!(back[1].pass, "pw");
        // a mask under another tag never picks up someone else's secret
        let other = unmasked_out(
            XOut {
                tag: "new".into(),
                pass: MASK.into(),
                ..Default::default()
            },
            &saved,
        );
        assert_eq!(other.pass, MASK);
        // a new value is kept
        let typed = unmasked_out(
            XOut {
                tag: "p".into(),
                pass: "new-pw".into(),
                ..Default::default()
            },
            &saved,
        );
        assert_eq!(typed.pass, "new-pw");
        let raw = format!("[{}]", wg);
        assert_eq!(
            unmasked_text(&masked_text(&raw), &raw),
            serde_json::from_str::<Value>(&raw).unwrap().to_string()
        );
    }

    #[test]
    fn link_values_are_only_what_xray_knows() {
        let ok = Inbound {
            protocol: "vless".into(),
            network: "xhttp".into(),
            fp: "chrome".into(),
            mode: "stream-up".into(),
            short_ids: "ab,0123456789abcdef".into(),
            ..Default::default()
        };
        assert!(check_link_values(&ok).is_ok());
        for bad in [
            Inbound {
                fp: "chrome&pbk=x".into(),
                ..ok.clone()
            },
            Inbound {
                mode: "auto&x=1".into(),
                ..ok.clone()
            },
            Inbound {
                flow: "xtls-rprx-direct".into(),
                ..ok.clone()
            },
            Inbound {
                short_ids: "abc".into(),
                ..ok.clone()
            },
            Inbound {
                short_ids: "0123456789abcdef01".into(),
                ..ok.clone()
            },
            Inbound {
                short_ids: "zz".into(),
                ..ok.clone()
            },
        ] {
            assert!(
                check_link_values(&bad).is_err(),
                "{:?}",
                (bad.fp, bad.mode, bad.flow, bad.short_ids)
            );
        }
    }

    #[test]
    fn a_user_the_server_stops_reporting_is_forgotten() {
        let st = |users: Value| json!({ "run": "r1", "users": users });
        note_traffic("nt1", &st(json!({ "-41": [100], "-42": [100] })), 1000);
        note_traffic("nt1", &st(json!({ "-41": [200], "-42": [100] })), 1010);
        // -42 never moved and is no longer reported; -41 moved and stays a while
        note_traffic("nt1", &st(json!({ "-41": [200] })), 1020);
        let has = |id: i64| {
            seen()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains_key(&("nt1".to_string(), id))
        };
        assert!(has(-41) && !has(-42));
        note_traffic("nt1", &st(json!({})), 1010 + 600);
        assert!(!has(-41));
    }

    #[test]
    fn shadowsocks_is_plain_tcp_and_udp_and_kcp_is_udp() {
        let ss = Inbound {
            protocol: "shadowsocks".into(),
            network: "tcp".into(),
            ..Default::default()
        };
        assert_eq!(ib_sockets(&ss), (true, true));
        assert_eq!(
            ib_sockets(&Inbound {
                protocol: "vless".into(),
                network: "kcp".into(),
                ..Default::default()
            }),
            (false, true)
        );
        assert_eq!(
            ib_sockets(&Inbound {
                protocol: "vless".into(),
                network: "ws".into(),
                ..Default::default()
            }),
            (true, false)
        );
    }

    #[test]
    fn settings_changed_at_once_are_all_kept() {
        let app = crate::test_app();
        let hs: Vec<_> = (0..8)
            .map(|i| {
                let a = app.clone();
                std::thread::spawn(move || {
                    let (_cfg, mut s) = edit(&a);
                    s.servers.push(XServer {
                        server: format!("s{}", i),
                        ..Default::default()
                    });
                    save(&a, &s);
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        let s = settings(&app);
        assert_eq!(s.servers.len(), 8);
        // one secret, made once
        assert_eq!(s.secret.len(), 40);
        assert_eq!(settings(&app).secret, s.secret);
    }

    #[test]
    fn limits_stop_an_inbound() {
        let mut ib = Inbound {
            total_gb: 1.0,
            ..Default::default()
        };
        assert_eq!(ib_state(&ib, 0), "");
        assert_eq!(ib_state(&ib, 2 * 1024 * 1024 * 1024), "depleted");
        ib.total_gb = 0.0;
        ib.expire = 1;
        assert_eq!(ib_state(&ib, 0), "expired");
    }

    #[test]
    fn automatic_certificates_use_the_domain() {
        let u = User {
            id: 3,
            username: "ali".into(),
            code: "99887766".into(),
            enabled: true,
            protocols: "xray".into(),
            ..emit::test_user()
        };
        let ib = Inbound {
            id: "a".into(),
            protocol: "trojan".into(),
            port: 443,
            network: "tcp".into(),
            security: "tls".into(),
            sni: "de.example.com".into(),
            acme: true,
            ..Default::default()
        };
        let l = link_with(&XraySettings::default(), &ib, &u, "1.2.3.4").unwrap();
        assert!(l.contains("@de.example.com:443?"), "{}", l);
        assert!(l.contains("sni=de.example.com"));
    }

    #[test]
    fn rules_only_point_at_known_outbounds() {
        let tags = vec!["direct".to_string(), "block".to_string(), "de".to_string()];
        let r = XRule {
            domain: "geosite:openai, domain:example.com".into(),
            users: vec![4],
            outbound: "de".into(),
            ..Default::default()
        };
        let v = rule_json(&r, &tags).unwrap();
        assert_eq!(v["domain"], json!(["geosite:openai", "domain:example.com"]));
        assert_eq!(v["user"], json!(["u4"]));
        assert!(rule_json(
            &XRule {
                outbound: "nope".into(),
                ..r.clone()
            },
            &tags
        )
        .is_none());
        assert!(rule_json(
            &XRule {
                outbound: "de".into(),
                ..Default::default()
            },
            &tags
        )
        .is_none());
    }

    #[test]
    fn a_deleted_user_leaves_the_inbounds_limited_to_it() {
        use std::sync::atomic::AtomicI64;
        use std::sync::{Arc, Mutex};
        let dir = std::env::temp_dir().join(format!("kanki-xforget-test-{}", rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let app = Arc::new(App {
            db: crate::db::Db::open(dir.join("kanki.db").to_str().unwrap()),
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
        let a = app
            .db
            .create_user("AAA", 0.0, 30, 1, "xray", "", "", 0)
            .unwrap();
        let b = app
            .db
            .create_user("BBB", 0.0, 30, 1, "xray", "", "", 0)
            .unwrap();
        save(
            &app,
            &XraySettings {
                inbounds: vec![
                    Inbound {
                        id: "only-a".into(),
                        only: vec![a.id],
                        ..Default::default()
                    },
                    Inbound {
                        id: "a-and-b".into(),
                        only: vec![a.id, b.id],
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
        );
        crate::api::delete_user(&app, a.id).unwrap();
        // the next new user gets the same number, and must not get A's inbound
        let c = app
            .db
            .create_user("CCC", 0.0, 30, 1, "xray", "", "", 0)
            .unwrap();
        assert_eq!(c.id, a.id);
        let s = settings(&app);
        assert_eq!(s.inbounds[0].only, vec![0]); // still nobody, not "everyone"
        assert_eq!(s.inbounds[1].only, vec![b.id]);
    }

    #[test]
    fn a_server_with_a_tunnel_gets_a_copy_of_each_link_through_iran() {
        use std::sync::atomic::AtomicI64;
        use std::sync::{Arc, Mutex};
        let dir = std::env::temp_dir().join(format!("kanki-xtwin-test-{}", rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let app = Arc::new(App {
            db: crate::db::Db::open(dir.join("kanki.db").to_str().unwrap()),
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
        let (p, q) = reality_keys();
        let x = XraySettings {
            on: true,
            servers: vec![XServer {
                server: "de".into(),
                address: "de.example.com".into(),
                ssl: false,
                ..Default::default()
            }],
            inbounds: vec![
                Inbound {
                    id: "t".into(),
                    server: "de".into(),
                    enabled: true,
                    protocol: "trojan".into(),
                    port: 2083,
                    network: "tcp".into(),
                    security: "tls".into(),
                    remark: "tr".into(),
                    ..Default::default()
                },
                Inbound {
                    id: "r".into(),
                    server: "de".into(),
                    enabled: true,
                    protocol: "vless".into(),
                    port: 443,
                    network: "tcp".into(),
                    security: "reality".into(),
                    dest: "www.microsoft.com:443".into(),
                    names: "www.microsoft.com".into(),
                    private: p,
                    public: q,
                    short_ids: "abcd".into(),
                    ..Default::default()
                },
                // a CDN link keeps its own address: no copy
                Inbound {
                    id: "c".into(),
                    server: "de".into(),
                    enabled: true,
                    protocol: "vless".into(),
                    port: 8080,
                    network: "ws".into(),
                    security: "none".into(),
                    link_host: "cdn.example.com".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        app.db.set("xray_cfg", &serde_json::to_string(&x).unwrap());
        // Iran → Germany: TCP 443 on Iran is 2083 here, 8443 on Iran is 443 here
        let t = crate::tunnelapi::Tunnel {
            id: "a".into(),
            entry: "ir".into(),
            exit: "de".into(),
            tcp: vec!["443:2083".into(), "8443:443".into()],
            enabled: true,
            carries: crate::tunnelapi::Carries {
                tcp: vec![(443, 2083), (8443, 443)],
                udp: vec![],
            },
            ..Default::default()
        };
        crate::tunnelapi::test_set(vec![t.clone()]);
        // the Iran servers: their address is the copies' address, nothing typed anywhere (3.61)
        let ir = crate::agents::TServer {
            id: "ir".into(),
            name: "Iran".into(),
            addr: "ir.example.com".into(),
            ..Default::default()
        };
        let ir2 = crate::agents::TServer {
            id: "ir2".into(),
            name: "Iran-2".into(),
            addr: "ir2.example.com".into(),
            ..Default::default()
        };
        crate::agents::save_servers(&app, &[ir, ir2]);
        let u = User {
            id: 3,
            username: "ali".into(),
            code: "99887766".into(),
            enabled: true,
            protocols: "xray".into(),
            ..emit::test_user()
        };
        let l = user_links_at(&app, &u);
        let names: Vec<&str> = l.iter().map(|x| x.0.as_str()).collect();
        // short names: where it leaves and the protocol (the server's name when its country is not known yet)
        assert_eq!(
            names,
            vec![
                "de · Trojan",
                "🇮🇷→de · Trojan",
                "de · VLESS TCP",
                "🇮🇷→de · VLESS TCP",
                "de · VLESS WS"
            ],
            "{:?}",
            l
        );
        // with its country known: its flag and the country; the tunnel copy has the Iran flag and an arrow first
        app.db.set("exit_geo", &json!({ "xray:de": { "ip": "1.2.3.4", "cc": "DE", "city": "Frankfurt", "ts": crate::util::now() } }).to_string());
        let l2 = user_links_at(&app, &u);
        assert_eq!(l2[0].0, "🇩🇪 Germany · Trojan");
        assert_eq!(l2[1].0, "🇮🇷→🇩🇪 Germany · Trojan");
        assert!(
            l2[0]
                .1
                .ends_with(&format!("#{}", pct("🇩🇪 Germany · Trojan"))),
            "{}",
            l2[0].1
        );
        assert!(l[0].1.contains("@de.example.com:2083?"), "{}", l[0].1);
        // through Iran on the port the tunnel carries; TLS keeps the server's own name
        assert!(l[1].1.contains("@ir.example.com:443?"), "{}", l[1].1);
        assert!(l[1].1.contains("sni=de.example.com"), "{}", l[1].1);
        assert!(
            l[3].1.contains("@ir.example.com:8443?") && l[3].1.contains("sni=www.microsoft.com"),
            "{}",
            l[3].1
        );
        assert!(l[4].1.contains("@cdn.example.com:"), "{}", l[4].1);
        // the tunnel off: only the server's own links
        let mut off = t.clone();
        off.enabled = false;
        crate::tunnelapi::test_set(vec![off]);
        assert_eq!(user_links_at(&app, &u).len(), 3);
        // the tunnel of Trojan's port made with Iran-2: the copy goes through Iran-2, on the port it carries; VLESS
        // (443) is carried by no tunnel and gets no copy that would lead nowhere
        let t2 = crate::tunnelapi::Tunnel {
            id: "b".into(),
            entry: "ir2".into(),
            exit: "de".into(),
            tcp: vec!["9443:2083".into()],
            enabled: true,
            carries: crate::tunnelapi::Carries {
                tcp: vec![(9443, 2083)],
                udp: vec![],
            },
            ..Default::default()
        };
        crate::tunnelapi::test_set(vec![t2.clone()]);
        // an address typed before 3.61 (server or Xray's own) changes nothing
        crate::twin::check_core(&json!({ "core": "xray", "host": "old.example.com" })).unwrap();
        app.db.set("srv_tunnel", &json!({ "de": { "on": true, "host": "old.example.com", "cores": { "xray": "old.example.com" } } }).to_string());
        let l = user_links_at(&app, &u);
        assert_eq!(l.len(), 4, "{:?}", l);
        assert!(l[1].1.contains("@ir2.example.com:9443?"), "{}", l[1].1);
        assert!(
            !l.iter().any(|x| x.1.contains("old.example.com")),
            "{:?}",
            l
        );
        assert!(
            !l.iter()
                .any(|x| x.0.starts_with("🇮🇷") && x.0.contains("VLESS")),
            "{:?}",
            l
        );
        // the app reads where each link goes and which two are one row
        let v = sub_info(&app, &u);
        let a = v.as_array().unwrap();
        assert_eq!(
            a.iter()
                .map(|x| x["via"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["direct", "tunnel", "direct", "direct"]
        );
        assert_eq!(a[0]["group"], a[1]["group"]);
        assert_ne!(a[0]["group"], a[2]["group"]);
        // the same tunnel moved to the other Iran server: the copy follows it at the next update
        let mut moved = t2.clone();
        moved.entry = "ir".into();
        crate::tunnelapi::test_set(vec![moved]);
        assert!(user_links_at(&app, &u)[1]
            .1
            .contains("@ir.example.com:9443?"));
    }

    #[test]
    fn a_cdn_domain_adds_a_link_beside_the_direct_one() {
        let (p, q) = reality_keys();
        let srv = XServer {
            server: "de".into(),
            address: "de.example.com".into(),
            ssl: true,
            cdn: "cdn.example.com".into(),
        };
        let ws = Inbound {
            id: "w".into(),
            server: "de".into(),
            enabled: true,
            protocol: "vless".into(),
            port: 443,
            network: "ws".into(),
            security: "tls".into(),
            path: "/ws".into(),
            alpn: "h2,http/1.1".into(),
            cdn: true,
            ..Default::default()
        };
        let grpc = Inbound {
            id: "g".into(),
            server: "de".into(),
            enabled: true,
            protocol: "trojan".into(),
            port: 2096,
            network: "grpc".into(),
            security: "tls".into(),
            service: "gx".into(),
            cdn: true,
            ..Default::default()
        };
        let plain = Inbound {
            id: "p".into(),
            server: "de".into(),
            enabled: true,
            protocol: "vmess".into(),
            port: 8080,
            network: "httpupgrade".into(),
            security: "none".into(),
            cdn: true,
            ..Default::default()
        };
        let reality = Inbound {
            id: "r".into(),
            server: "de".into(),
            enabled: true,
            protocol: "vless".into(),
            port: 443,
            network: "tcp".into(),
            security: "reality".into(),
            dest: "www.microsoft.com:443".into(),
            names: "www.microsoft.com".into(),
            private: p,
            public: q,
            short_ids: "abcd".into(),
            cdn: true,
            ..Default::default()
        };
        let s = XraySettings {
            on: true,
            servers: vec![srv],
            inbounds: vec![ws.clone(), grpc.clone(), plain.clone(), reality.clone()],
            ..Default::default()
        };
        let u = User {
            id: 3,
            username: "ali".into(),
            code: "99887766".into(),
            enabled: true,
            protocols: "xray".into(),
            ..emit::test_user()
        };
        // the direct link keeps the server's own domain
        let d = link_with(&s, &ws, &u, "de.example.com").unwrap();
        assert!(
            d.contains("@de.example.com:443?") && !d.contains("cdn.example.com"),
            "{}",
            d
        );
        // the CDN copy: the CDN domain as address, Host and SNI; HTTP/1.1 for WebSocket
        let (n, c) = link_cdn(&s, &ws, &u).unwrap();
        assert!(n.ends_with(" · CDN"));
        assert!(
            c.contains("@cdn.example.com:443?")
                && c.contains("host=cdn.example.com")
                && c.contains("sni=cdn.example.com")
                && c.contains("alpn=http%2F1.1"),
            "{}",
            c
        );
        let (_, g) = link_cdn(&s, &grpc, &u).unwrap();
        assert!(
            g.contains("@cdn.example.com:2096?")
                && g.contains("sni=cdn.example.com")
                && !g.contains("alpn="),
            "{}",
            g
        );
        assert!(link_cdn(&s, &plain, &u).unwrap().1.starts_with("vmess://"));
        // REALITY never goes through the CDN, even with the switch on
        assert!(link_cdn(&s, &reality, &u).is_none());
        assert_eq!(
            cdn_unfit(&reality, "cdn.example.com"),
            "REALITY cannot go through a CDN"
        );
        // switch off, no CDN domain, a port the CDN does not pass, a Host of its own: no copy
        assert!(link_cdn(
            &s,
            &Inbound {
                cdn: false,
                ..ws.clone()
            },
            &u
        )
        .is_none());
        let s2 = XraySettings {
            servers: vec![XServer {
                server: "de".into(),
                address: "de.example.com".into(),
                ..Default::default()
            }],
            ..s.clone()
        };
        assert!(link_cdn(&s2, &ws, &u).is_none());
        assert!(link_cdn(
            &s,
            &Inbound {
                port: 9443,
                ..ws.clone()
            },
            &u
        )
        .is_none());
        assert!(link_cdn(
            &s,
            &Inbound {
                host: "de.example.com".into(),
                ..ws.clone()
            },
            &u
        )
        .is_none());
        assert!(link_cdn(
            &s,
            &Inbound {
                host: "cdn.example.com".into(),
                ..ws.clone()
            },
            &u
        )
        .is_some());
        // the server: 3.85: Cloudflare's header is trusted only on a CDN-only inbound (its port open to the CDN alone,
        // every link through its CDN address); an inbound users can also reach directly never trusts it, or a
        // direct client could write any address there
        let users = vec![u.clone()];
        assert!(inbound_json(&ws, &users)["streamSettings"]["sockopt"].is_null());
        let only = Inbound {
            cdn_only: true,
            cdn_address: "cdn.example.com".into(),
            ..ws.clone()
        };
        assert_eq!(
            inbound_json(&only, &users)["streamSettings"]["sockopt"]["trustedXForwardedFor"],
            json!(["CF-Connecting-IP"])
        );
        assert!(inbound_json(
            &Inbound {
                cdn_address: String::new(),
                ..only.clone()
            },
            &users
        )["streamSettings"]["sockopt"]
            .is_null());
        assert!(inbound_json(&reality, &users)["streamSettings"]["sockopt"].is_null());
        // a CDN-only inbound without a CDN address is refused
        let mut no_addr = Inbound {
            cdn_only: true,
            ..ws.clone()
        };
        assert!(check_cdn_address(&s, &mut no_addr)
            .unwrap_err()
            .contains("CDN address"));
        let mut ok = only.clone();
        assert!(check_cdn_address(&s, &mut ok).is_ok());
    }

    #[test]
    fn ss2022_keys_have_the_right_size() {
        assert_eq!(
            crate::util::b64decode(&ss_user_key(
                &User {
                    code: "x".into(),
                    ..Default::default()
                },
                "2022-blake3-aes-128-gcm"
            ))
            .unwrap()
            .len(),
            16
        );
        assert_eq!(
            crate::util::b64decode(&ss_user_key(
                &User {
                    code: "x".into(),
                    ..Default::default()
                },
                "2022-blake3-aes-256-gcm"
            ))
            .unwrap()
            .len(),
            32
        );
    }
}

/// `KX_OUT=dir cargo test xray_configs -- --ignored`: writes one config per kind of inbound (checked
/// with `xray run -test` by hand) and their share links.
#[cfg(test)]
mod emit {
    use super::*;

    #[test]
    #[ignore]
    fn xray_configs() {
        let out = std::env::var("KX_OUT").expect("KX_OUT");
        let ck = rcgen::generate_simple_self_signed(vec!["x.example.com".to_string()]).unwrap();
        let (cert, key) = (ck.cert.pem(), ck.key_pair.serialize_pem());
        let u = User {
            id: 7,
            username: "mahtab87".into(),
            code: "1234567890123456789".into(),
            enabled: true,
            protocols: "xray".into(),
            ..test_user()
        };
        let mut n = 0;
        for proto in ["vless", "vmess", "trojan", "shadowsocks"] {
            for net in ["tcp", "ws", "grpc", "httpupgrade", "xhttp", "kcp"] {
                for sec in ["none", "tls", "reality"] {
                    if proto == "shadowsocks" && (sec != "none" || net != "tcp") {
                        continue;
                    }
                    if sec == "reality"
                        && (!["vless", "trojan"].contains(&proto)
                            || !["tcp", "grpc", "xhttp"].contains(&net))
                    {
                        continue;
                    }
                    n += 1;
                    let (p, q) = reality_keys();
                    let ib = Inbound {
                        id: format!("t{}", n),
                        remark: format!("{}-{}-{}", proto, net, sec),
                        enabled: true,
                        server: "local".into(),
                        protocol: proto.into(),
                        port: 20000 + n,
                        network: net.into(),
                        security: sec.into(),
                        path: "/p".into(),
                        host: "x.example.com".into(),
                        service: "svc".into(),
                        flow: if proto == "vless" && net == "tcp" && sec != "none" {
                            "xtls-rprx-vision".into()
                        } else {
                            String::new()
                        },
                        ss_method: "2022-blake3-aes-128-gcm".into(),
                        ss_key: b64_std(&[9u8; 16]),
                        sni: "x.example.com".into(),
                        cert: cert.clone(),
                        key: key.clone(),
                        dest: "www.microsoft.com:443".into(),
                        names: "www.microsoft.com".into(),
                        private: p,
                        public: q,
                        short_ids: "a1b2c3d4".into(),
                        sniffing: true,
                        ..Default::default()
                    };
                    let s = XraySettings {
                        on: true,
                        servers: vec![XServer {
                            server: "local".into(),
                            address: "203.0.113.9".into(),
                            ..Default::default()
                        }],
                        inbounds: vec![ib.clone()],
                        block_private: true,
                        block_bt: true,
                        ..Default::default()
                    };
                    std::fs::write(
                        format!("{}/{}.json", out, ib.remark),
                        build_config(&s, "local", std::slice::from_ref(&u)).to_string(),
                    )
                    .unwrap();
                    let l = link_with(&s, &ib, &u, "203.0.113.9").unwrap();
                    std::fs::write(format!("{}/{}.link", out, ib.remark), l).unwrap();
                }
            }
        }
    }

    /// `KX_OUT=dir cargo test xray_advanced -- --ignored`: one config with every extra option.
    #[test]
    #[ignore]
    fn xray_advanced() {
        let out = std::env::var("KX_OUT").expect("KX_OUT");
        let ck = rcgen::generate_simple_self_signed(vec!["x.example.com".to_string()]).unwrap();
        let (cert, key) = (ck.cert.pem(), ck.key_pair.serialize_pem());
        let u = User {
            id: 7,
            username: "mahtab87".into(),
            code: "1234567890123456789".into(),
            enabled: true,
            protocols: "xray".into(),
            ..test_user()
        };
        let (p, q) = reality_keys();
        let base = Inbound {
            enabled: true,
            server: "local".into(),
            sniffing: true,
            sniff_dest: vec!["http".into(), "tls".into(), "quic".into(), "fakedns".into()],
            sniff_override: true,
            sniff_meta: false,
            ..Default::default()
        };
        let ibs = vec![
            Inbound {
                id: "ws".into(),
                protocol: "vless".into(),
                port: 21001,
                network: "ws".into(),
                security: "tls".into(),
                path: "/w".into(),
                heartbeat: 30,
                sni: "x.example.com".into(),
                cert: cert.clone(),
                key: key.clone(),
                tls_min: "1.2".into(),
                reject_sni: true,
                proxy_protocol: true,
                listen: "0.0.0.0".into(),
                ..base.clone()
            },
            Inbound {
                id: "xh".into(),
                protocol: "vless".into(),
                port: 21002,
                network: "xhttp".into(),
                security: "reality".into(),
                path: "/x".into(),
                x_padding: "100-1000".into(),
                dest: "www.microsoft.com:443".into(),
                names: "www.microsoft.com".into(),
                private: p.clone(),
                public: q.clone(),
                short_ids: "ab12".into(),
                xver: 0,
                max_time_diff: 60000,
                ..base.clone()
            },
            Inbound {
                id: "kcp".into(),
                protocol: "vmess".into(),
                port: 21003,
                network: "kcp".into(),
                security: "none".into(),
                kcp_mtu: 1350,
                kcp_tti: 20,
                kcp_up: 50,
                kcp_down: 100,
                kcp_cong: true,
                ..base.clone()
            },
            Inbound {
                id: "fb".into(),
                protocol: "trojan".into(),
                port: 21004,
                network: "tcp".into(),
                security: "tls".into(),
                sni: "x.example.com".into(),
                cert: cert.clone(),
                key: key.clone(),
                fallbacks: vec![
                    Fallback {
                        dest: "8080".into(),
                        ..Default::default()
                    },
                    Fallback {
                        path: "/ws".into(),
                        dest: "127.0.0.1:2002".into(),
                        xver: 1,
                        ..Default::default()
                    },
                    Fallback {
                        alpn: "h2".into(),
                        dest: "8081".into(),
                        ..Default::default()
                    },
                ],
                ..base.clone()
            },
            Inbound {
                id: "vf".into(),
                protocol: "vless".into(),
                port: 21005,
                network: "tcp".into(),
                security: "tls".into(),
                flow: "xtls-rprx-vision".into(),
                cert_file: "CERTFILE".into(),
                key_file: "KEYFILE".into(),
                sni: "x.example.com".into(),
                fallbacks: vec![Fallback {
                    dest: "80".into(),
                    ..Default::default()
                }],
                ..base.clone()
            },
            Inbound {
                id: "gr".into(),
                protocol: "vless".into(),
                port: 21006,
                network: "grpc".into(),
                security: "reality".into(),
                service: "g".into(),
                multi_mode: true,
                dest: "www.apple.com:443".into(),
                names: "www.apple.com".into(),
                private: p.clone(),
                public: q.clone(),
                short_ids: "cd34".into(),
                sniff_meta: true,
                ..base.clone()
            },
        ];
        let vless_link = link_with(&XraySettings::default(), &ibs[1], &u, "203.0.113.9").unwrap();
        let vmess_link = link_with(&XraySettings::default(), &ibs[2], &u, "203.0.113.9").unwrap();
        let tro_link = link_with(&XraySettings::default(), &ibs[3], &u, "203.0.113.9").unwrap();
        let ss = Inbound {
            id: "ss".into(),
            protocol: "shadowsocks".into(),
            port: 21007,
            ss_method: "2022-blake3-aes-256-gcm".into(),
            ss_key: b64_std(&[3u8; 32]),
            ..base.clone()
        };
        let ss_link = link_with(&XraySettings::default(), &ss, &u, "203.0.113.9").unwrap();
        let mut ibs = ibs;
        ibs.push(ss);
        let s = XraySettings {
            on: true,
            servers: vec![XServer {
                server: "local".into(),
                address: "203.0.113.9".into(),
                ..Default::default()
            }],
            inbounds: ibs,
            block_private: true,
            block_bt: true,
            block_ads: true,
            block_ir: true,
            log_level: "info".into(),
            domain_strategy: "IPIfNonMatch".into(),
            dns: "1.1.1.1, https://dns.google/dns-query".into(),
            ipv4: true,
            outs: vec![
                XOut {
                    tag: "s5".into(),
                    kind: "socks".into(),
                    address: "127.0.0.1".into(),
                    port: 1080,
                    user: "a".into(),
                    pass: "b".into(),
                    ..Default::default()
                },
                XOut {
                    tag: "hp".into(),
                    kind: "http".into(),
                    address: "127.0.0.1".into(),
                    port: 3128,
                    ..Default::default()
                },
                XOut {
                    tag: "de".into(),
                    kind: "link".into(),
                    link: vless_link,
                    ..Default::default()
                },
                XOut {
                    tag: "vm".into(),
                    kind: "link".into(),
                    link: vmess_link,
                    ..Default::default()
                },
                XOut {
                    tag: "tr".into(),
                    kind: "link".into(),
                    link: tro_link,
                    ..Default::default()
                },
                XOut {
                    tag: "sso".into(),
                    kind: "link".into(),
                    link: ss_link,
                    ..Default::default()
                },
                XOut {
                    tag: "js".into(),
                    kind: "json".into(),
                    json: r#"{"protocol":"freedom","settings":{"domainStrategy":"UseIPv6"}}"#
                        .into(),
                    ..Default::default()
                },
                XOut {
                    tag: "bh".into(),
                    kind: "blackhole".into(),
                    ..Default::default()
                },
            ],
            rule_list: vec![
                XRule {
                    domain: "geosite:openai\ndomain:example.com".into(),
                    outbound: "de".into(),
                    ..Default::default()
                },
                XRule {
                    ip: "8.8.8.8/32, geoip:us".into(),
                    port: "53,443,1000-2000".into(),
                    network: "tcp,udp".into(),
                    outbound: "s5".into(),
                    ..Default::default()
                },
                XRule {
                    users: vec![7],
                    inbound: vec!["ws".into()],
                    protocol: "tls".into(),
                    outbound: "block".into(),
                    ..Default::default()
                },
            ],
            default_out: "de".into(),
            ..Default::default()
        };
        std::fs::write(
            format!("{}/advanced.json", out),
            serde_json::to_string_pretty(&build_config(&s, "local", std::slice::from_ref(&u)))
                .unwrap(),
        )
        .unwrap();
        std::fs::write(format!("{}/adv.crt", out), &cert).unwrap();
        std::fs::write(format!("{}/adv.key", out), &key).unwrap();
    }

    /// `KX_OUT=dir cargo test xray_chain -- --ignored`: a server (VLESS over WS, REALITY over TCP, SS-2022)
    /// and a client whose outbounds are made from the server's share links.
    #[test]
    #[ignore]
    fn xray_chain() {
        let out = std::env::var("KX_OUT").expect("KX_OUT");
        let u = User {
            id: 9,
            username: "chain1".into(),
            code: "55554444333322221111".into(),
            enabled: true,
            protocols: "xray".into(),
            ..test_user()
        };
        let (p, q) = reality_keys();
        let ibs = vec![
            Inbound {
                id: "w".into(),
                enabled: true,
                server: "local".into(),
                protocol: "vless".into(),
                port: 22001,
                network: "ws".into(),
                security: "none".into(),
                path: "/c".into(),
                ..Default::default()
            },
            Inbound {
                id: "r".into(),
                enabled: true,
                server: "local".into(),
                protocol: "vless".into(),
                port: 22002,
                network: "tcp".into(),
                security: "reality".into(),
                flow: "xtls-rprx-vision".into(),
                dest: "www.microsoft.com:443".into(),
                names: "www.microsoft.com".into(),
                private: p,
                public: q,
                short_ids: "1a2b".into(),
                ..Default::default()
            },
            Inbound {
                id: "s".into(),
                enabled: true,
                server: "local".into(),
                protocol: "shadowsocks".into(),
                port: 22003,
                ss_method: "2022-blake3-aes-128-gcm".into(),
                ss_key: b64_std(&[5u8; 16]),
                ..Default::default()
            },
            Inbound {
                id: "t".into(),
                enabled: true,
                server: "local".into(),
                protocol: "trojan".into(),
                port: 22004,
                network: "grpc".into(),
                security: "none".into(),
                service: "gg".into(),
                ..Default::default()
            },
        ];
        let srv = XraySettings {
            on: true,
            inbounds: ibs.clone(),
            ..Default::default()
        };
        std::fs::write(
            format!("{}/server.json", out),
            build_config(&srv, "local", std::slice::from_ref(&u)).to_string(),
        )
        .unwrap();
        for (i, ib) in ibs.iter().enumerate() {
            let link = link_with(&srv, ib, &u, "127.0.0.1").unwrap();
            let o = link_outbound(&link).unwrap();
            let mut ob = o.clone();
            ob["tag"] = json!("up");
            let cli = json!({
                "log": { "loglevel": "warning" },
                "inbounds": [{ "port": 23001 + i, "listen": "127.0.0.1", "protocol": "socks", "settings": { "udp": false } }],
                "outbounds": [ob],
            });
            std::fs::write(format!("{}/client{}.json", out, i), cli.to_string()).unwrap();
        }
    }

    pub(super) fn test_user() -> User {
        User {
            id: 0,
            username: String::new(),
            code: String::new(),
            limit_gb: 0.0,
            used_bytes: 0,
            expires_at: 0,
            max_conn: 0,
            enabled: true,
            protocols: String::new(),
            nodes: String::new(),
            notes: String::new(),
            tg_id: 0,
            created_at: 0,
            last_seen: 0,
            online: 0,
            warned: 0,
            tier_raw: String::new(),
            cred: 0,
            strict: true,
        }
    }
}

#[cfg(test)]
mod cdn_tests {
    use super::*;

    fn ws_tls(cdn_address: &str) -> Inbound {
        Inbound {
            id: "c1".into(),
            remark: "DE".into(),
            enabled: true,
            server: "local".into(),
            protocol: "vless".into(),
            port: 443,
            network: "ws".into(),
            security: "tls".into(),
            path: "/ws".into(),
            cdn_address: cdn_address.into(),
            ..Default::default()
        }
    }

    fn settings_with(ibs: Vec<Inbound>, cdn: &str) -> XraySettings {
        XraySettings {
            on: true,
            servers: vec![XServer {
                server: "local".into(),
                address: "203.0.113.9".into(),
                cdn: cdn.into(),
                ..Default::default()
            }],
            inbounds: ibs,
            secret: "s".into(),
            ..Default::default()
        }
    }

    fn user() -> User {
        User {
            id: 7,
            username: "ali".into(),
            code: "1234567890".into(),
            enabled: true,
            protocols: "xray,hy2".into(),
            limit_gb: 10.0,
            ..Default::default()
        }
    }

    fn outbound_of(l: &str) -> Value {
        link_outbound(l).unwrap()
    }

    /// VLESS encryption: the server gets its private key, the link the public one, and nothing shows the private one
    #[test]
    fn an_encrypted_vless_gives_each_side_its_own_key() {
        let app = crate::test_app();
        let u = user();
        let s = settings_with(vec![], "");
        let mut ib = ws_tls("");
        assert_eq!(inbound_json(&ib, &[])["settings"]["decryption"], "none");
        (ib.enc_private, ib.enc_public) = reality_keys();
        ib.vless_enc = "random".into();
        let mut v = inbound_json(&ib, &[]);
        assert_eq!(
            v["settings"]["decryption"],
            format!("mlkem768x25519plus.random.600s.{}", ib.enc_private)
        );
        let l = link(&app, &s, &ib, &u).unwrap();
        assert!(!l.contains(&ib.enc_private));
        let o = outbound_of(&l);
        assert_eq!(
            o["settings"]["vnext"][0]["users"][0]["encryption"],
            format!("mlkem768x25519plus.random.0rtt.{}", ib.enc_public)
        );
        mask_private(&mut v);
        assert!(!v.to_string().contains(&ib.enc_private));
        // switched off: the keys stay, nothing uses them
        ib.vless_enc.clear();
        assert_eq!(inbound_json(&ib, &[])["settings"]["decryption"], "none");
        assert!(link(&app, &s, &ib, &u).unwrap().contains("encryption=none"));
    }

    /// A site found to be on a CDN is called so only while the inbound still points at it
    #[test]
    fn a_changed_target_is_no_relay_any_more() {
        let mut ib = Inbound {
            id: "relay-test".into(),
            security: "reality".into(),
            dest: "www.example.com:443".into(),
            ..Default::default()
        };
        relays().lock().unwrap_or_else(|e| e.into_inner()).insert(
            ib.id.clone(),
            ("www.example.com:443".into(), "Cloudflare".into()),
        );
        assert_eq!(relay_of(&ib), "Cloudflare");
        ib.dest = "www.samsung.com:443".into();
        assert_eq!(relay_of(&ib), "");
    }

    #[test]
    fn a_cdn_address_is_dialled_with_the_cdn_domain_as_host_and_sni() {
        let app = crate::test_app();
        let u = user();
        // a domain behind the CDN: dialled, and it is also the Host and the SNI
        let s = settings_with(vec![], "");
        let ib = ws_tls("Edge.Example.com.");
        let mut checked = ib.clone();
        check_cdn_address(&s, &mut checked).unwrap();
        assert_eq!(checked.cdn_address, "edge.example.com");
        let o = outbound_of(&link(&app, &s, &checked, &u).unwrap());
        assert_eq!(o["settings"]["vnext"][0]["address"], "edge.example.com");
        assert_eq!(o["settings"]["vnext"][0]["port"], 443);
        assert_eq!(
            o["streamSettings"]["wsSettings"]["host"],
            "edge.example.com"
        );
        assert_eq!(
            o["streamSettings"]["tlsSettings"]["serverName"],
            "edge.example.com"
        );
        assert_eq!(
            o["streamSettings"]["tlsSettings"]["alpn"],
            json!(["http/1.1"])
        );
        // a clean CDN IP: dialled, the CDN domain comes from the server's CDN domain
        let s = settings_with(vec![], "front.example.com");
        let mut ip = ws_tls("104.16.1.1");
        check_cdn_address(&s, &mut ip).unwrap();
        let o = outbound_of(&link(&app, &s, &ip, &u).unwrap());
        assert_eq!(o["settings"]["vnext"][0]["address"], "104.16.1.1");
        assert_eq!(
            o["streamSettings"]["wsSettings"]["host"],
            "front.example.com"
        );
        assert_eq!(
            o["streamSettings"]["tlsSettings"]["serverName"],
            "front.example.com"
        );
        // no CDN address: straight to the server's own address
        let o = outbound_of(&link(&app, &s, &ws_tls(""), &u).unwrap());
        assert_eq!(o["settings"]["vnext"][0]["address"], "203.0.113.9");
    }

    #[test]
    fn a_cdn_address_is_refused_where_a_cdn_cannot_carry_the_inbound() {
        let s = settings_with(vec![], "");
        let check = |ib: Inbound| check_cdn_address(&s, &mut ib.clone());
        assert!(check(ws_tls("")).is_ok());
        for bad in [
            "a b.example.com",
            "exa_mple.com",
            "https://edge.example.com",
            "edge.example.com/x",
            "localhost",
            &"a".repeat(300),
        ] {
            assert!(check(ws_tls(bad)).is_err(), "{}", bad);
        }
        let r = check(Inbound {
            security: "reality".into(),
            network: "tcp".into(),
            ..ws_tls("edge.example.com")
        });
        assert_eq!(r.unwrap_err(), "REALITY cannot go through a CDN");
        assert!(check(Inbound {
            network: "tcp".into(),
            ..ws_tls("edge.example.com")
        })
        .is_err());
        assert!(check(Inbound {
            protocol: "shadowsocks".into(),
            ..ws_tls("edge.example.com")
        })
        .is_err());
        assert!(check(Inbound {
            port: 8444,
            ..ws_tls("edge.example.com")
        })
        .is_err());
        assert!(check(Inbound {
            link_host: "x.example.com".into(),
            ..ws_tls("edge.example.com")
        })
        .is_err());
        // an IP alone does not say which domain the CDN serves
        assert!(check(ws_tls("104.16.1.1")).is_err());
        assert!(check(Inbound {
            host: "front.example.com".into(),
            ..ws_tls("104.16.1.1")
        })
        .is_ok());
    }

    #[test]
    fn with_a_cdn_address_every_link_and_config_goes_through_it() {
        let app = crate::test_app();
        let u = app
            .db
            .create_user("ali", 10.0, 30, 1, "xray", "", "", 0)
            .unwrap();
        let s = settings_with(
            vec![
                ws_tls("edge.example.com"),
                Inbound {
                    id: "d1".into(),
                    port: 2096,
                    ..ws_tls("")
                },
            ],
            "front.example.com",
        );
        app.db.set("xray_cfg", &serde_json::to_string(&s).unwrap());
        let m = links_meta(&app, &u);
        // the CDN inbound: one link, through the CDN (no direct or server-CDN copy); the other: direct + its server-CDN copy is off
        let c1: Vec<&LinkMeta> = m.iter().filter(|x| x.group.ends_with(":c1")).collect();
        assert_eq!(c1.len(), 1);
        assert_eq!(c1[0].via, "cdn");
        assert!(
            c1[0].link.contains("@edge.example.com:443"),
            "{}",
            c1[0].link
        );
        let d1: Vec<&LinkMeta> = m.iter().filter(|x| x.group.ends_with(":d1")).collect();
        assert_eq!((d1.len(), d1[0].via), (1, "direct"));
        assert!(d1[0].link.contains("@203.0.113.9:2096"), "{}", d1[0].link);
        // the full client configs follow the links
        let cfgs = user_client_configs(&app, &u).unwrap();
        assert_eq!(cfgs.len(), 2);
        let addr = |c: &Value| {
            c["outbounds"][0]["settings"]["vnext"][0]["address"]
                .as_str()
                .unwrap_or("")
                .to_string()
        };
        assert_eq!(addr(&cfgs[0]), "edge.example.com");
        assert_eq!(addr(&cfgs[1]), "203.0.113.9");
        for c in &cfgs {
            assert_eq!(c["outbounds"][0]["tag"], "proxy");
            assert_eq!(c["inbounds"][0]["listen"], "127.0.0.1");
            assert_eq!(c["inbounds"][0]["port"], CLIENT_SOCKS_PORT);
            assert!(c["outbounds"]
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o["tag"] == "direct"));
            assert!(c["dns"]["servers"]
                .as_array()
                .is_some_and(|d| !d.is_empty()));
        }
        // a link that is not ours cannot become a config
        assert!(client_config(&app, "x", "http://203.0.113.9/").is_err());
    }
}
