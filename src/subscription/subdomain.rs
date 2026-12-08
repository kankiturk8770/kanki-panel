//! Separate subscription domain.
//!
//! The panel adds a second site to the Caddyfile for the domain the admin typed. Caddy gets its SSL
//! certificate by itself (Let's Encrypt, HTTP-01 on port 80 / TLS-ALPN on 443) and serves ONLY the
//! subscription page, the config downloads and the font on it; the admin panel is not reachable
//! through that domain. When the certificate cannot be obtained, the old Caddyfile is put back, so a
//! wrong domain never breaks the panel.
//!
//! Servers added while this domain was the panel's link address (before 3.9) were given it as the
//! panel's address: the agent and join paths (all checked by their own tokens) are passed on too, so
//! those servers reach the panel.
use crate::api::err;
use crate::guard;
use crate::App;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

type St = State<Arc<App>>;

use crate::caddy::CADDYFILE;
const BEGIN: &str = "# kanki-sub begin";
const END: &str = "# kanki-sub end";

pub fn router() -> Router<Arc<App>> {
    Router::new().route("/api/sub-domain", get(status).post(apply))
}

pub(crate) fn valid_domain(d: &str) -> bool {
    if d.len() < 4 || d.len() > 253 || !d.contains('.') || d.parse::<std::net::IpAddr>().is_ok() {
        return false;
    }
    d.split('.').all(|l| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// Servers that still talk to the panel through this domain (pre-3.9 installs): `/tunnel`, `/join` and `/dl` stay
/// on it while one of them was seen in the last 30 days (and for 30 days after the update that brought this rule)
const LEGACY_DAYS: i64 = 30;
static LEGACY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Whether old servers still need the agent paths on the subscription domain (read from the settings)
pub fn legacy_agents(app: &App) -> bool {
    let now = crate::util::now();
    let since = app
        .db
        .get("sub_domain_legacy_since")
        .trim()
        .parse::<i64>()
        .unwrap_or(0);
    let since = if since == 0 {
        app.db.set("sub_domain_legacy_since", &now.to_string());
        now
    } else {
        since
    };
    let seen = app
        .db
        .get("sub_domain_agent_seen")
        .trim()
        .parse::<i64>()
        .unwrap_or(0);
    now - since.max(seen) < LEGACY_DAYS * 86400
}

/// An agent path asked through the subscription domain: remembered (at most once an hour) so those paths stay
pub fn note_agent_host(app: &App, host: &str, path: &str) {
    if !agent_path(path) {
        return;
    }
    let d = app.db.get("sub_domain");
    let h = host
        .split(':')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if d.is_empty() || h != d.trim().to_ascii_lowercase() {
        return;
    }
    let now = crate::util::now();
    if now
        - app
            .db
            .get("sub_domain_agent_seen")
            .trim()
            .parse::<i64>()
            .unwrap_or(0)
        > 3600
    {
        app.db.set("sub_domain_agent_seen", &now.to_string());
    }
}

/// The client downloads the subscription page offers: public on this domain, not an agent's path
pub const PUBLIC_DL: [&str; 4] = [
    "/dl/v2rayn-win",
    "/dl/v2rayng-apk",
    "/dl/amnezia-win",
    "/dl/amnezia-apk",
];

/// A path only an old server's agent asks for (3.85: a user downloading a client app kept the legacy agent paths
/// open on this domain for ever)
fn agent_path(path: &str) -> bool {
    (path.starts_with("/tunnel/") || path.starts_with("/join/") || path.starts_with("/dl/"))
        && !PUBLIC_DL.contains(&path)
}

/// The site of the subscription domain. Only the subscription, config, font and Telegram-shop paths and (3.77.1) the
/// Kanki app's own API and its return link pass; the Telegram admin API and the admin panel's own assets never (3.68).
fn block(domain: &str, port: &str) -> String {
    let legacy = if LEGACY.load(std::sync::atomic::Ordering::Relaxed) {
        " /tunnel/* /join/* /dl/*"
    } else {
        ""
    };
    format!(
        "{b}\n{d} {{\n  @deny path /tg/api/admin/* /assets/panel/*\n  handle @deny {{\n    respond 404\n  }}\n  @pub path /sub/* /api/config/* /assets/* /tg/* /api/app/* /dl/v2rayn-win /dl/v2rayng-apk /dl/amnezia-win /dl/amnezia-apk{l}\n  handle @pub {{\n    reverse_proxy 127.0.0.1:{p}\n  }}\n  handle {{\n    respond 404\n  }}\n  header {{\n    Strict-Transport-Security \"max-age=31536000\"\n    X-Content-Type-Options nosniff\n    Referrer-Policy no-referrer\n    -Server\n  }}\n}}\n{e}\n",
        b = BEGIN, d = domain, p = port, e = END, l = legacy
    )
}

/// New Caddyfile text. `Some(domain)`: our block is (re)written and automatic HTTPS is switched on
/// (the main site keeps using its own certificate files, so it is not affected). `None`: our block is
/// removed and the installer's `auto_https off` comes back.
fn build(old: &str, domain: Option<&str>, port: &str) -> String {
    let mut skip = false;
    let mut s = String::new();
    for l in old.lines() {
        let t = l.trim();
        if t == BEGIN {
            skip = true;
            continue;
        }
        if t == END {
            skip = false;
            continue;
        }
        if skip {
            continue;
        }
        if domain.is_some() && t == "auto_https off" {
            s.push_str("  auto_https disable_redirects\n");
        } else if domain.is_none() && t == "auto_https disable_redirects" {
            s.push_str("  auto_https off\n");
        } else {
            s.push_str(l);
            s.push('\n');
        }
    }
    if let Some(d) = domain {
        while s.ends_with("\n\n") {
            s.pop();
        }
        s.push('\n');
        s.push_str(&block(d, port));
    }
    s
}

/// 80 and 443 for Caddy's certificate and the site (kept by the firewall as this domain's own; closed again
/// with it unless something else still needs them). Blocking.
fn firewall(on: bool) {
    let want = if on {
        vec![crate::fw::rule(80, false), crate::fw::rule(443, false)]
    } else {
        vec![]
    };
    crate::fw::sync("subdomain", want);
}

/// How long the name of a new domain may take to resolve
const LOOKUP_SECS: u64 = 8;

/// Waits until Caddy answers on 443 for this name with a certificate that browsers trust.
async fn wait_tls(domain: &str) -> bool {
    let addr: SocketAddr = match "127.0.0.1:443".parse() {
        Ok(a) => a,
        Err(_) => return false,
    };
    let client = match reqwest::Client::builder()
        .resolve(domain, addr)
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(6))
        .build()
    {
        Ok(c) => c,
        Err(_) => return false,
    };
    let url = format!("https://{}/sub/x", domain);
    for _ in 0..15 {
        tokio::time::sleep(Duration::from_secs(4)).await;
        if client.get(&url).send().await.is_ok() {
            return true;
        }
    }
    false
}

fn caddy_error() -> String {
    let (_, out) = crate::sys::run("journalctl", &["-u", "caddy", "-n", "80", "--no-pager"], 20);
    let l = out
        .lines()
        .rev()
        .find(|l| l.contains("error"))
        .unwrap_or("")
        .to_string();
    l.chars()
        .rev()
        .take(320)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

/// At start: the subscription domain is set but the Caddyfile has no (or an older) block for it — after
/// a restore or a move the installer wrote a fresh Caddyfile — so it is written again.
pub fn ensure_on_start(app: &App) {
    LEGACY.store(legacy_agents(app), std::sync::atomic::Ordering::Relaxed);
    let d = app.db.get("sub_domain").trim().to_string();
    let Some(port) = app
        .env
        .get("PANEL_PORT")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    if d.is_empty() || !valid_domain(&d) {
        return;
    }
    // a plain thread at start (not a runtime's): waiting here is fine
    let _caddy = crate::caddy::lock().blocking_lock();
    let old = match std::fs::read_to_string(CADDYFILE) {
        Ok(t) => t,
        Err(e) => {
            eprintln!(
                "subscription domain {}: {} cannot be read: {}",
                d, CADDYFILE, e
            );
            return;
        }
    };
    let new = build(&old, Some(&d), &port);
    if new == old {
        return;
    }
    match crate::caddy::write_and_reload(&new) {
        Ok(()) => {
            firewall(true);
            eprintln!("subscription domain {}: Caddy site written again", d)
        }
        Err(e) => {
            eprintln!("subscription domain {}: {}", d, e);
            crate::caddy::restore("subscription domain", &old);
        }
    }
}

async fn status(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    let cf = std::fs::read_to_string(CADDYFILE).unwrap_or_default();
    Json(json!({ "domain": app.db.get("sub_domain"), "caddy": !cf.is_empty(), "in_caddyfile": cf.contains(BEGIN) })).into_response()
}

async fn apply(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "settings");
    let raw = b
        .get("domain")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let d = raw
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();
    let port = app
        .env
        .get("PANEL_PORT")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let Some(port) = port else {
        return err(
            StatusCode::BAD_REQUEST,
            "PANEL_PORT is not set: this works only on the main panel server",
        );
    };
    if !d.is_empty() {
        if !valid_domain(&d) {
            return err(StatusCode::BAD_REQUEST, "Write a domain like sub.example.ir (English letters; use the punycode form for a Persian domain)");
        }
        if d == app
            .env
            .get("DOMAIN")
            .map(|s| s.trim().to_lowercase())
            .unwrap_or_default()
        {
            return err(
                StatusCode::BAD_REQUEST,
                "This is the panel's own domain. Use another domain for the subscription links",
            );
        }
        let found = tokio::time::timeout(
            Duration::from_secs(LOOKUP_SECS),
            tokio::net::lookup_host((d.as_str(), 443)),
        )
        .await;
        let resolves = match found {
            Ok(Ok(mut it)) => it.next().is_some(),
            _ => false,
        };
        if !resolves {
            return err(StatusCode::BAD_REQUEST, "The domain does not resolve yet. Add an A record that points to this server's IP, wait a few minutes and try again");
        }
    }
    // one change of the Caddyfile at a time (the CDN domain writes it too): held until this one is done or undone
    let _caddy = crate::caddy::lock().lock().await;
    let old = match std::fs::read_to_string(CADDYFILE) {
        Ok(s) => s,
        Err(_) => return err(StatusCode::BAD_REQUEST, "Caddy is not installed here (no /etc/caddy/Caddyfile). This needs the standard install of the panel"),
    };
    let undo = |old: String| async move {
        if let Err(e) =
            tokio::task::spawn_blocking(move || crate::caddy::restore("subscription domain", &old))
                .await
        {
            eprintln!(
                "subscription domain: the old Caddyfile was not put back: {}",
                e
            );
        }
    };

    // empty = remove
    if d.is_empty() {
        let new = build(&old, None, &port);
        let r = tokio::task::spawn_blocking(move || crate::caddy::write_and_reload(&new))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        if let Err(e) = r {
            undo(old).await;
            return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
        }
        app.db.set("sub_domain", "");
        if let Err(e) = tokio::task::spawn_blocking(|| firewall(false)).await {
            eprintln!("subscription domain: firewall: {}", e);
        }
        return Json(json!({ "ok": true, "domain": "" })).into_response();
    }

    LEGACY.store(legacy_agents(&app), std::sync::atomic::Ordering::Relaxed);
    let new = build(&old, Some(&d), &port);
    let r = tokio::task::spawn_blocking(move || crate::caddy::write_and_reload(&new))
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
    if let Err(e) = r {
        undo(old).await;
        return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    if let Err(e) = tokio::task::spawn_blocking(|| firewall(true)).await {
        eprintln!("subscription domain: firewall: {}", e);
    }

    if !wait_tls(&d).await {
        let detail = tokio::task::spawn_blocking(caddy_error)
            .await
            .unwrap_or_else(|e| e.to_string());
        undo(old).await;
        // the ports stay as the domain that was there before needs them
        let before = !app.db.get("sub_domain").trim().is_empty();
        if let Err(e) = tokio::task::spawn_blocking(move || firewall(before)).await {
            eprintln!("subscription domain: firewall: {}", e);
        }
        return err(
            StatusCode::BAD_GATEWAY,
            &format!(
                "No SSL certificate was issued, nothing was changed. The domain must point DIRECTLY (no CDN / proxy) to this server and ports 80 and 443 must be open and free. {}",
                detail
            ),
        );
    }
    app.db.set("sub_domain", &d);
    Json(json!({ "ok": true, "domain": d })).into_response()
}
