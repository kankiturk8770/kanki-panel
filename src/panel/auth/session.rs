//! Who asks: a session of the page, or a token with its scopes
use super::*;

/// The admin page's session cookie (3.68): HttpOnly, so the page's script never holds the session
pub const SESSION_COOKIE: &str = "kanki_session";

/// The header the admin page sends with every call: a cookie only counts with it, and a page of another site
/// cannot add it (CSRF)
pub const ADMIN_HEADER: &str = "x-kanki-admin";

/// A login session that was not used for this long ends (3.68; `session_idle_min` changes it)
pub(super) const SESSION_IDLE_MIN: i64 = 120;

/// When a session or an API key was used is written down once in this many seconds: every request of an open page took the
/// database's write lock for it
pub(super) const TOUCH_EVERY: i64 = 60;

/// A use noted at `at` is to be noted anew (also one of the future: the clock was set back since)
fn touch_due(at: i64) -> bool {
    !(0..TOUCH_EVERY).contains(&(now() - at))
}

pub(super) fn bearer(h: &HeaderMap) -> String {
    let t = h
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let t = t.trim_start_matches("Bearer ").trim().to_string();
    if !t.is_empty() {
        return t;
    }
    if h.get(ADMIN_HEADER).and_then(|v| v.to_str().ok()) != Some("1") {
        return String::new();
    }
    cookie(h, SESSION_COOKIE).unwrap_or_default()
}

/// One cookie's value
pub(super) fn cookie(h: &HeaderMap, name: &str) -> Option<String> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| {
            let (k, v) = kv.trim().split_once('=')?;
            (k == name
                && !v.is_empty()
                && v.len() <= 128
                && v.bytes().all(|c| c.is_ascii_alphanumeric()))
            .then(|| v.to_string())
        })
}

/// `Set-Cookie` of a session (`max_age` 0 = remove it)
pub(super) fn session_cookie(token: &str, max_age: i64) -> String {
    format!(
        "{}={}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={}",
        SESSION_COOKIE, token, max_age
    )
}

pub(super) fn idle_limit(app: &App) -> i64 {
    app.db
        .get("session_idle_min")
        .parse::<i64>()
        .unwrap_or(SESSION_IDLE_MIN)
        .clamp(5, 24 * 60)
        * 60
}

/// Who is calling: Some((actor, scopes)) — sessions get every scope.
pub fn identify(app: &App, h: &HeaderMap) -> Option<(String, Vec<String>)> {
    identify_with(app, h, true)
}

pub(super) fn identify_with(
    app: &App,
    h: &HeaderMap,
    touch: bool,
) -> Option<(String, Vec<String>)> {
    let t = bearer(h);
    if t.is_empty() {
        return None;
    }
    let hash = sha256_hex(&t);
    // 3.68: a session also ends after `idle_limit` without a request (read before the database lock is taken)
    let idle_from = now() - idle_limit(app);
    let sess: Option<(String, String, i64)> = app.db.with(|c| {
        c.query_row(
            "SELECT id, username, last_seen FROM sessions WHERE hash=?1 AND expires>?2 AND last_seen>?3",
            rusqlite::params![hash, now(), idle_from],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok()
    });
    if let Some((id, user, seen)) = sess {
        if touch && touch_due(seen) {
            if let Err(e) = app.db.exec(
                "UPDATE sessions SET last_seen=?1 WHERE id=?2",
                &[&now(), &id],
            ) {
                eprintln!("auth: when a session was last used is not saved: {}", e);
            }
        }
        return Some((user, vec!["admin".into()]));
    }
    let tok: Option<(i64, String, String, i64)> = app.db.with(|c| {
        c.query_row(
            "SELECT id, name, scopes, COALESCE(last_used,0) FROM api_tokens WHERE hash=?1 AND expires>?2",
            rusqlite::params![hash, now()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .ok()
    });
    if let Some((id, name, scopes, used)) = tok {
        if touch && touch_due(used) {
            if let Err(e) = app.db.exec(
                "UPDATE api_tokens SET last_used=?1 WHERE id=?2",
                &[&now(), &id],
            ) {
                eprintln!("auth: when an API key was last used is not saved: {}", e);
            }
        }
        return Some((
            format!("token:{}", name),
            scopes.split(',').map(|s| s.trim().to_string()).collect(),
        ));
    }
    None
}

pub fn has_scope(scopes: &[String], need: &str) -> bool {
    scopes
        .iter()
        .any(|s| s == "admin" || s == need || (need == "users:read" && s == "users:write"))
}

/// Route guard: Ok(actor) or a 401/403 response
#[allow(clippy::result_large_err)] // the error is the ready axum answer (401/403)
pub fn check(app: &App, h: &HeaderMap, scope: &str) -> Result<String, Response> {
    check_gate(app, h, scope, true)
}

/// `check` without the «2FA required» gate: the routes the page needs to show the security settings and turn
/// 2FA on (`/api/me`, `GET /api/security`)
#[allow(clippy::result_large_err)]
pub(super) fn check_open(app: &App, h: &HeaderMap, scope: &str) -> Result<String, Response> {
    check_gate(app, h, scope, false)
}

#[allow(clippy::result_large_err)]
pub(super) fn check_gate(
    app: &App,
    h: &HeaderMap,
    scope: &str,
    gate: bool,
) -> Result<String, Response> {
    match identify(app, h) {
        None => Err(deny()),
        // 3.68: «2FA required» means it: a login session does nothing but set up 2FA until it is on
        Some((actor, _)) if gate && is_login_session(&actor) && app.db.on("force_2fa") && !app.db.on("totp_on") => {
            Err((StatusCode::FORBIDDEN, Json(json!({"error": "2FA is required by policy: turn it on first (Security › 2FA)", "need_2fa": true}))).into_response())
        }
        Some((actor, scopes)) => {
            if has_scope(&scopes, scope) {
                Ok(actor)
            } else {
                Err((StatusCode::FORBIDDEN, Json(json!({"error": format!("missing scope {}", scope)}))).into_response())
            }
        }
    }
}

/// The actor is an admin's login session (not an API token or one of the bots' in-process keys)
pub(super) fn is_login_session(actor: &str) -> bool {
    !reserved_admin_name(actor)
}

/// Session-only guard (security-sensitive actions can't be done with API tokens). «2FA required» holds here too:
/// a login session without 2FA does nothing session-only but turn it on (`check_session_open`).
#[allow(clippy::result_large_err)] // the error is the ready axum answer (401/403)
pub fn check_session(app: &App, h: &HeaderMap) -> Result<String, Response> {
    session_gate(app, h, true)
}

/// `check_session` without the «2FA required» gate: only setting 2FA up and turning it on
#[allow(clippy::result_large_err)]
pub(super) fn check_session_open(app: &App, h: &HeaderMap) -> Result<String, Response> {
    session_gate(app, h, false)
}

#[allow(clippy::result_large_err)]
pub(super) fn session_gate(app: &App, h: &HeaderMap, gate: bool) -> Result<String, Response> {
    match identify(app, h) {
        // the in-process keys of the bots are not a login either: they may only do what their own bridge allows
        Some((actor, _)) if is_login_session(&actor) => {
            if gate && app.db.on("force_2fa") && !app.db.on("totp_on") {
                return Err((StatusCode::FORBIDDEN, Json(json!({"error": "2FA is required by policy: turn it on first (Security › 2FA)", "need_2fa": true}))).into_response());
            }
            Ok(actor)
        }
        Some(_) => Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error": "login session required"})),
        )
            .into_response()),
        None => Err(deny()),
    }
}

pub(super) fn current_session_id(app: &App, h: &HeaderMap) -> String {
    let hash = sha256_hex(&bearer(h));
    app.db.with(|c| {
        c.query_row("SELECT id FROM sessions WHERE hash=?1", [hash], |r| {
            r.get::<_, String>(0)
        })
        .unwrap_or_default()
    })
}

/// A signed-in admin session for the tests: its bearer token
#[cfg(test)]
pub fn test_session(app: &App) -> String {
    let t = rand_token(32);
    app.db
        .exec(
            "INSERT INTO sessions(id,hash,username,ip,ua,created,last_seen,expires) VALUES(?1,?2,'admin','203.0.113.1','test',?3,?3,?4)",
            &[&rand_token(8), &sha256_hex(&t), &now(), &(now() + 3600)],
        )
        .expect("test session");
    t
}

pub(super) async fn revoke_others(State(app): St, h: HeaderMap) -> Response {
    if let Err(r) = check_session(&app, &h) {
        return r;
    }
    let cur = current_session_id(&app, &h);
    ended(app.db.exec("DELETE FROM sessions WHERE id<>?1", &[&cur]))
}

pub(super) async fn revoke_session(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = check_session(&app, &h) {
        return r;
    }
    ended(app.db.exec("DELETE FROM sessions WHERE id=?1", &[&id]))
}

/// The answer after sign-ins or API keys were ended. One that could not be ended still works: that is never «done»
pub(super) fn ended(r: Result<usize, String>) -> Response {
    match r {
        Ok(_) => Json(json!({"ok": true})).into_response(),
        Err(e) => {
            eprintln!("auth: not ended: {}", e);
            crate::api::err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the database could not be written: nothing was ended, try again",
            )
        }
    }
}
