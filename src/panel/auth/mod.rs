//! Authentication & security center: sessions, scoped API tokens, TOTP 2FA,
//! IP allow/deny policy, login history, audit log, brute-force protection.
use crate::util::{self, client_ip, now, rand_token, sha256_hex, user_agent};
use crate::App;
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use std::sync::Arc;

mod audit;
mod login;
mod session;
#[cfg(test)]
mod tests;
mod totp;

pub use audit::*;
pub use login::*;
pub use session::*;
use totp::*;

type St = State<Arc<App>>;

pub const SCOPES: &[&str] = &[
    "users:read",
    "users:write",
    "nodes",
    "settings",
    "backup",
    "admin",
];

pub fn deny() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"error": "unauthorized"})),
    )
        .into_response()
}

fn bad(msg: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({"error": msg}))).into_response()
}

pub fn admin_user(app: &App) -> String {
    let u = app.db.get("admin_user");
    if u.is_empty() {
        app.env.get("ADMIN_USER").cloned().unwrap_or_default()
    } else {
        u
    }
}

pub fn admin_pass_hash(app: &App) -> String {
    let p = app.db.get("admin_pass");
    if p.is_empty() {
        app.env.get("ADMIN_PASS").cloned().unwrap_or_default()
    } else {
        p
    }
}

#[macro_export]
macro_rules! guard {
    ($app:expr, $h:expr, $scope:expr) => {
        match $crate::auth::check(&$app, &$h, $scope) {
            Ok(a) => a,
            Err(r) => return r,
        }
    };
}

// ================================================================ middleware: IP policy + audit
/// The address headers are only believed when they come from Caddy on this machine. A caller that reaches the
/// panel's port straight (a `PANEL_BIND` other than 127.0.0.1) could otherwise name any address, pass the IP
/// allowlist and the login limit, or claim 127.0.0.1, which the limits leave alone.
fn trust_proxy_only(req: &mut Request) {
    let peer = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip());
    if let Some(ip) = peer {
        if !ip.is_loopback() {
            if let Ok(v) = header::HeaderValue::from_str(&ip.to_string()) {
                req.headers_mut().insert("x-forwarded-for", v);
            }
        }
    }
}

fn is_admin_surface(path: &str) -> bool {
    (path.starts_with("/api/") && !path.starts_with("/api/config/"))
        || path == "/admin"
        || path.starts_with("/admin/")
}

/// A path the Iran relay may carry a client's signed address to: one it forwards, never the login or the admin surface
fn relay_path(path: &str, target: &str) -> bool {
    crate::subiran::allowed_path(target) && path != "/api/login" && !is_admin_surface(path)
}

pub fn ip_allowed(app: &App, ip: &str) -> bool {
    let allow = app.db.get("ip_allow");
    let deny = app.db.get("ip_deny");
    if !deny.trim().is_empty() && util::in_any(ip, &deny) {
        return false;
    }
    if !allow.trim().is_empty() && !util::in_any(ip, &allow) {
        return false;
    }
    true
}

pub async fn middleware(State(app): St, mut req: Request, next: Next) -> Response {
    // the panel is being moved to a new server: what changes here would be lost there
    if crate::migrate::frozen()
        && crate::migrate::refused_while_moving(req.method(), req.uri().path())
    {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": "the panel is moving to a new server: changes wait until the move is done or cancelled (Backup › Move)"}))).into_response();
    }
    // 3.69: the trusted Iran subscription relay signs each client's address (`subiran::relay_header`): that address
    // counts for the limits (one abusive client no longer locks out every Iranian user behind the relay). A header
    // that does not check out is dropped and the request is taken like any other.
    // Only the paths the relay forwards take it: the login and the admin surface never do (the relay never carries
    // them), so a relay header there is refused outright.
    let target = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_default();
    let has_relay = req.headers().contains_key(crate::subiran::RELAY_HEADER);
    if has_relay && !relay_path(req.uri().path(), &target) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let relayed = if has_relay {
        crate::subiran::verified_client(
            &app,
            req.headers(),
            req.method().as_str(),
            &target,
            util::now(),
        )
    } else {
        None
    };
    req.headers_mut().remove(crate::subiran::RELAY_HEADER);
    match relayed.and_then(|ip| header::HeaderValue::from_str(&ip).ok()) {
        Some(v) => {
            req.headers_mut().insert("x-forwarded-for", v);
        }
        None => trust_proxy_only(&mut req),
    }
    let path = req.uri().path().to_string();
    if let Some(host) = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
    {
        crate::subdomain::note_agent_host(&app, host, &path);
    }
    let method = req.method().clone();
    let ip = client_ip(req.headers());
    if is_admin_surface(&path) && !ip_allowed(&app, &ip) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    // the restore (128 MiB) and app (200 MiB) uploads, and any other big body: not a byte is read for someone who
    // is not signed in (3.68: the app upload and every body over 1 MiB too)
    let big = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .map(|n| n > 1 << 20)
        .unwrap_or(false)
        || req.headers().get(header::TRANSFER_ENCODING).is_some();
    let upload = path == "/api/restore"
        || (path == "/api/apps" && req.method() == Method::POST)
        || (big && path.starts_with("/api/") && path != "/api/login");
    if upload && identify_with(&app, req.headers(), false).is_none() {
        return deny();
    }
    // the app upload (200 MiB) is read only for a caller with the settings scope its handler asks for
    if path == "/api/apps" && req.method() == Method::POST {
        if let Err(r) = check(&app, req.headers(), "settings") {
            return r;
        }
    }
    // 3.69: a restore replaces the whole panel: only a login session gets its 128 MiB read (an API token is
    // refused here, before the body, not after it was buffered)
    if path == "/api/restore" {
        if let Err(r) = check_session(&app, req.headers()) {
            return r;
        }
    }
    // HTTPS only: Caddy says when a request came to it over plain http
    let sub = crate::limit::is_sub_path(&path);
    let plain = req
        .headers()
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.eq_ignore_ascii_case("http"))
        .unwrap_or(false);
    // 3.68: every API, the Telegram mini app's API, the move and the join paths too
    let https_only = sub
        || path.starts_with("/api/")
        || path.starts_with("/tg/api/")
        || path.starts_with("/move/")
        || path.starts_with("/join/");
    if plain && https_only {
        return (StatusCode::FORBIDDEN, "HTTPS only").into_response();
    }
    // spam and guessing: the login, and the subscription paths (an address that keeps asking for unknown codes waits)
    use crate::limit::{hit, over, LOGIN, SUB, SUB_MISS};
    if path == "/api/login" && !hit("login", &ip, LOGIN.0, LOGIN.1) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": "too many requests, wait a minute"})),
        )
            .into_response();
    }
    // 3.68: no address is exempt (a caller without a proxy header was taken for "this machine" and never limited)
    let limited = sub;
    if let Some((name, max, win)) = crate::limit::public_path_limit(&path) {
        if !hit(name, &ip, max, win) {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, "60")],
                "too many requests",
            )
                .into_response();
        }
    }
    if limited && (over("sub_miss", &ip, SUB_MISS.0, SUB_MISS.1) || !hit("sub", &ip, SUB.0, SUB.1))
    {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "60")],
            "too many requests",
        )
            .into_response();
    }
    let audited = (path.starts_with("/api/")
        && method != Method::GET
        && path != "/api/login"
        && !path.starts_with("/api/config/"))
        || sensitive_read(&method, &path)
        || path.starts_with("/move/")
        || (path.starts_with("/join/") && method != Method::GET);
    let actor = if audited {
        identify_with(&app, req.headers(), false).map(|a| a.0)
    } else {
        None
    };
    let res = next.run(req).await;
    if limited
        && res
            .headers()
            .get("x-kanki-reason")
            .is_some_and(|v| v == "unknown")
    {
        hit("sub_miss", &ip, SUB_MISS.0, SUB_MISS.1);
    }
    if audited {
        let st = res.status().as_u16() as i64;
        // a server this very request deleted is not named
        let path = crate::cleanup::unnamed(&app, path);
        match actor {
            Some(a) => audit(&app, &a, method.as_str(), &path, st, &ip, ""),
            // 3.68: refused calls of someone not signed in are counted, not written: a flood of them cannot push
            // the real entries out of the 5000-row audit. Token-checked paths (/move, /join) are always written.
            None if (st == 401 || st == 403) && path.starts_with("/api/") => {
                hit("audit_anon", &ip, u32::MAX, 3600);
            }
            None => audit(&app, "anonymous", method.as_str(), &path, st, &ip, ""),
        }
    }
    res
}

/// Reads that hand out secrets: written in the audit like changes (backup, a server's install command)
fn sensitive_read(m: &Method, path: &str) -> bool {
    *m == Method::GET
        && (path == "/api/backup"
            || (path.starts_with("/api/servers/") && path.ends_with("/command")))
}

// ================================================================ routes
pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/me", get(me))
        .route("/api/security", get(security_get))
        .route("/api/security/password", post(change_password))
        .route("/api/security/policy", post(policy))
        .route("/api/security/2fa/setup", post(totp_setup))
        .route("/api/security/2fa/enable", post(totp_enable))
        .route("/api/security/2fa/disable", post(totp_disable))
        .route("/api/security/revoke-others", post(revoke_others))
        .route("/api/security/sessions/:id", delete(revoke_session))
        .route("/api/security/tokens", post(token_create))
        .route("/api/security/tokens/:id", delete(token_delete))
}

pub fn ui_settings(app: &App) -> Value {
    let g = |k: &str| app.db.get(k);
    json!({
        "panel_name": g("panel_name"), "lang": g("lang"), "theme": g("theme"), "color": g("color"),
        "refresh": g("refresh").parse::<i64>().unwrap_or(15), "version": crate::VERSION,
        "logo": g("logo"),
        "def_gb": g("def_gb"), "def_days": g("def_days"), "def_conns": g("def_conns"),
    })
}

async fn me(State(app): St, h: HeaderMap) -> Response {
    let actor = match check_open(&app, &h, "users:read") {
        Ok(a) => a,
        Err(r) => return r,
    };
    let mut v = ui_settings(&app);
    v["user"] = json!(actor);
    v["need_2fa"] = json!(app.db.on("force_2fa") && !app.db.on("totp_on"));
    v["totp_on"] = json!(app.db.on("totp_on"));
    v["force_2fa"] = json!(app.db.on("force_2fa"));
    v["default_protocols"] = json!(app.db.get("default_protocols"));
    v["default_tier"] = json!(crate::access::Tier::parse(&app.db.get("default_tier"))
        .unwrap_or(crate::access::Tier::Vip)
        .as_str());
    Json(v).into_response()
}

async fn security_get(State(app): St, h: HeaderMap) -> Response {
    if let Err(r) = check_open(&app, &h, "admin") {
        return r;
    }
    let cur = current_session_id(&app, &h);
    let read = app.db.with(|c| -> rusqlite::Result<(Vec<Value>, Vec<Value>, Vec<Value>, Vec<Value>)> {
        let mut s = c.prepare("SELECT id,username,ip,ua,created,last_seen,expires FROM sessions WHERE expires>?1 ORDER BY last_seen DESC")?;
        let sessions = s.query_map([now()], |r| Ok(json!({
            "id": r.get::<_, String>(0)?, "username": r.get::<_, String>(1)?, "ip": r.get::<_, String>(2)?,
            "ua": r.get::<_, String>(3)?, "created": r.get::<_, i64>(4)?, "last_seen": r.get::<_, i64>(5)?, "expires": r.get::<_, i64>(6)?,
        })))?.collect::<rusqlite::Result<Vec<Value>>>()?;
        let mut s = c.prepare("SELECT id,name,prefix,scopes,created,last_used,expires FROM api_tokens ORDER BY id DESC")?;
        let tokens = s.query_map([], |r| Ok(json!({
            "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "prefix": r.get::<_, String>(2)?,
            "scopes": r.get::<_, String>(3)?, "created": r.get::<_, i64>(4)?, "last_used": r.get::<_, i64>(5)?, "expires": r.get::<_, i64>(6)?,
        })))?.collect::<rusqlite::Result<Vec<Value>>>()?;
        let mut s = c.prepare("SELECT ts,username,ip,method,ok FROM login_log ORDER BY id DESC LIMIT 50")?;
        let logins = s.query_map([], |r| Ok(json!({
            "ts": r.get::<_, i64>(0)?, "username": r.get::<_, String>(1)?, "ip": r.get::<_, String>(2)?,
            "method": r.get::<_, String>(3)?, "ok": r.get::<_, i64>(4)? == 1,
        })))?.collect::<rusqlite::Result<Vec<Value>>>()?;
        let mut s = c.prepare("SELECT ts,actor,method,path,status,ip FROM audit ORDER BY id DESC LIMIT 100")?;
        let audit = s.query_map([], |r| Ok(json!({
            "ts": r.get::<_, i64>(0)?, "actor": r.get::<_, String>(1)?, "method": r.get::<_, String>(2)?,
            "path": r.get::<_, String>(3)?, "status": r.get::<_, i64>(4)?, "ip": r.get::<_, String>(5)?,
        })))?.collect::<rusqlite::Result<Vec<Value>>>()?;
        Ok((sessions, tokens, logins, audit))
    });
    let (sessions, tokens, logins, audit) = match read {
        Ok(x) => x,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("the security data cannot be read: {}", e)})),
            )
                .into_response()
        }
    };
    Json(json!({
        "admin_user": admin_user(&app), "totp_on": app.db.on("totp_on"), "force_2fa": app.db.on("force_2fa"),
        "ip_allow": app.db.get("ip_allow"), "ip_deny": app.db.get("ip_deny"), "session_hours": app.db.get("session_hours"),
        "my_ip": client_ip(&h), "current_session": cur,
        // 3.68: the audit's hash chain is unbroken (no row was changed or removed in the middle)
        "audit_intact": matches!(audit_broken(&app), Ok(None)),
        "sessions": sessions, "tokens": tokens, "logins": logins, "audit": audit,
        "scopes": SCOPES,
        // the panel listens only on this machine, behind Caddy's HTTPS (old installs listened on every address)
        "https_only": app.env.get("PANEL_BIND").map(|b| b == "127.0.0.1" || b == "::1" || b == "localhost").unwrap_or(true),
    }))
    .into_response()
}

/// The shortest admin password (3.68)
pub const MIN_PASSWORD: usize = 12;

/// Step-up for the security settings (3.68): the admin's password again in `current`, with the login's lock per
/// address, so a stolen session alone cannot change the IP policy, 2FA or make API tokens
#[allow(clippy::result_large_err)] // the error is the ready axum answer
pub(crate) async fn step_up(app: &App, h: &HeaderMap, b: &Value) -> Result<(), Response> {
    let ip = client_ip(h);
    if !begin_try(app, &ip) {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": "too many attempts, try again in an hour"})),
        )
            .into_response());
    }
    if !password_ok(&admin_pass_hash(app), b["current"].as_str().unwrap_or("")).await {
        log_login(app, &admin_user(app), &ip, "step-up", false);
        return Err((StatusCode::FORBIDDEN, Json(json!({"error": "your current password is needed for this (wrong or missing)", "need_password": true}))).into_response());
    }
    undo_fail(app, &ip);
    Ok(())
}

async fn change_password(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    if let Err(r) = check_session(&app, &h) {
        return r;
    }
    // the same lock as the login: a stolen session cannot guess the password here either
    let ip = client_ip(&h);
    if !begin_try(&app, &ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": "too many attempts, try again in an hour"})),
        )
            .into_response();
    }
    let cur = b["current"].as_str().unwrap_or("");
    if !password_ok(&admin_pass_hash(&app), cur).await {
        log_login(&app, &admin_user(&app), &ip, "password-change", false);
        return bad("current password is wrong");
    }
    undo_fail(&app, &ip);
    let user = b["username"].as_str().unwrap_or("").trim();
    let pass = b["password"].as_str().unwrap_or("");
    if pass.chars().count() < MIN_PASSWORD {
        return bad(&format!(
            "password must be at least {} characters",
            MIN_PASSWORD
        ));
    }
    if reserved_admin_name(user) {
        return bad("this username is reserved, pick another");
    }
    if !user.is_empty() {
        app.db.set("admin_user", user);
    }
    let pw = pass.to_string();
    let hash = match tokio::task::spawn_blocking(move || util::hash_password(&pw)).await {
        Ok(h) if !h.is_empty() => h,
        Ok(_) => return bad("could not save the password, try again"),
        Err(e) => {
            eprintln!("password: not hashed: {}", e);
            return bad("could not save the password, try again");
        }
    };
    app.db.set("admin_pass", &hash);
    // every other session ends with the old password
    let cur_id = current_session_id(&app, &h);
    if let Err(e) = app.db.exec("DELETE FROM sessions WHERE id<>?1", &[&cur_id]) {
        eprintln!("password: the other sessions were not ended: {}", e);
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": "the password changed but the other sessions could not be ended: sign them out in Security"}))).into_response();
    }
    Json(json!({"ok": true})).into_response()
}

async fn policy(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    if let Err(r) = check_session(&app, &h) {
        return r;
    }
    if let Err(r) = step_up(&app, &h, &b).await {
        return r;
    }
    // a field left out keeps its value; a list is addresses or networks, every entry
    let allow = b["ip_allow"]
        .as_str()
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| app.db.get("ip_allow"));
    let deny_l = b["ip_deny"]
        .as_str()
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| app.db.get("ip_deny"));
    for (name, l) in [("allow list", &allow), ("deny list", &deny_l)] {
        if let Err(e) = util::valid_cidr_list(l) {
            return bad(&format!("{}: {}", name, e));
        }
    }
    let ip = client_ip(&h);
    // never lock yourself out
    if !allow.is_empty() && !util::in_any(&ip, &allow) {
        return bad(&format!("your current IP {} is not in the allow list", ip));
    }
    if !deny_l.is_empty() && util::in_any(&ip, &deny_l) {
        return bad(&format!("your current IP {} is in the deny list", ip));
    }
    let hours = b["session_hours"]
        .as_i64()
        .or_else(|| b["session_hours"].as_str().and_then(|s| s.parse().ok()))
        .or_else(|| app.db.get("session_hours").parse().ok())
        .unwrap_or(24)
        .clamp(1, 24 * 90);
    let force = b["force_2fa"]
        .as_bool()
        .unwrap_or_else(|| app.db.on("force_2fa"));
    if force && !app.db.on("totp_on") {
        return bad("enable 2FA first, then you can enforce it");
    }
    app.db.set("ip_allow", &allow);
    app.db.set("ip_deny", &deny_l);
    app.db.set("session_hours", &hours.to_string());
    app.db.set("force_2fa", if force { "1" } else { "0" });
    Json(json!({"ok": true})).into_response()
}

async fn token_create(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    if let Err(r) = check_session(&app, &h) {
        return r;
    }
    if let Err(r) = step_up(&app, &h, &b).await {
        return r;
    }
    let name = b["name"].as_str().unwrap_or("").trim().to_string();
    if name.is_empty() {
        return bad("name required");
    }
    let scopes: Vec<String> = b["scopes"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .filter(|s| SCOPES.contains(s))
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();
    if scopes.is_empty() {
        return bad("pick at least one scope");
    }
    // 3.68: every token ends: 1 to 365 days (90 when not given)
    let days = b["days"].as_i64().unwrap_or(90);
    if !(1..=365).contains(&days) {
        return bad("days: 1 to 365");
    }
    let expires = now() + days * 86400;
    let t = format!("kk_{}", rand_token(44));
    let prefix: String = t.chars().take(8).collect();
    let r = app.db.exec(
        "INSERT INTO api_tokens(name,hash,prefix,scopes,created,expires) VALUES(?1,?2,?3,?4,?5,?6)",
        &[
            &name,
            &sha256_hex(&t),
            &prefix,
            &scopes.join(","),
            &now(),
            &expires,
        ],
    );
    match r {
        Ok(_) => Json(json!({"token": t, "expires": expires})).into_response(),
        Err(e) => bad(&e),
    }
}

async fn token_delete(State(app): St, h: HeaderMap, Path(id): Path<i64>) -> Response {
    if let Err(r) = check_session(&app, &h) {
        return r;
    }
    session::ended(app.db.exec("DELETE FROM api_tokens WHERE id=?1", &[&id]))
}
