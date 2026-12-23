//! The login, and what stops guessing
use super::*;

/// 5 wrong logins from one address in an hour lock it for an hour from the 5th
pub(super) const MAX_FAILS: u32 = 5;

pub(super) const FAIL_WINDOW: i64 = 60 * 60;

pub(super) fn fail(app: &App, ip: &str) {
    let mut m = app.login_fails.lock().unwrap_or_else(|e| e.into_inner());
    count_fail(&mut m, ip);
}

pub(super) fn count_fail(m: &mut std::collections::HashMap<String, (u32, i64)>, ip: &str) {
    // forget old entries so the table cannot grow without limit (many source addresses)
    crate::limit::trim(m, 5000, MAX_FAILS, FAIL_WINDOW, now());
    let e = m.entry(util::limit_key(ip)).or_insert((0, now()));
    if now() - e.1 >= FAIL_WINDOW {
        *e = (0, now());
    }
    e.0 = e.0.saturating_add(1);
    // the lock hour starts at the last wrong try
    if e.0 >= MAX_FAILS {
        e.1 = now();
    }
}

/// Starts a password try from `ip`: false when the address is locked. The try is counted as wrong
/// before the password is checked, so tries sent all at once cannot pass the lock while they wait for
/// PBKDF2; `undo_fail` takes it back when the password was right.
pub(super) fn begin_try(app: &App, ip: &str) -> bool {
    let mut m = app.login_fails.lock().unwrap_or_else(|e| e.into_inner());
    if matches!(m.get(&util::limit_key(ip)), Some((n, t)) if *n >= MAX_FAILS && now() - *t < FAIL_WINDOW)
    {
        return false;
    }
    count_fail(&mut m, ip);
    true
}

pub(super) fn undo_fail(app: &App, ip: &str) {
    let mut m = app.login_fails.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = m.get_mut(&util::limit_key(ip)) {
        e.0 = e.0.saturating_sub(1);
    }
}

/// A stored hash with the same work as a real one: checked when the username is wrong, so the answer
/// takes as long as for a wrong password (the time does not tell whether the name exists).
pub(super) const DUMMY_HASH: &str = "pbkdf2$600000$kankidummysalt00$0000000000000000000000000000000000000000000000000000000000000000";

/// Checks the admin password off the async worker threads (PBKDF2 takes about a tenth of a second of CPU)
/// At most this many password checks at once (each is ~0.3 s of one core): a burst of logins cannot take every
/// worker thread or the whole CPU (3.68)
pub(super) const PASSWORD_CHECKS: usize = 2;

pub(super) async fn password_ok(stored: &str, pass: &str) -> bool {
    static GATE: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    let gate = GATE.get_or_init(|| tokio::sync::Semaphore::new(PASSWORD_CHECKS));
    let Ok(_permit) = gate.acquire().await else {
        return false;
    };
    let (st, pw) = (stored.to_string(), pass.to_string());
    tokio::task::spawn_blocking(move || util::check_password(&st, &pw))
        .await
        .unwrap_or(false)
}

/// Names the panel itself uses for API keys, tokens and the bot's admins: an admin called like this could not do
/// session-only actions (security, 2FA, password)
pub fn reserved_admin_name(u: &str) -> bool {
    matches!(u, "api-key" | "bot-admin" | "report-bot")
        || u.starts_with("token:")
        || u.starts_with("telegram:")
}

pub(super) async fn login(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    let ip = client_ip(&h);
    if !begin_try(&app, &ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": "too many attempts, try again in an hour"})),
        )
            .into_response();
    }
    let u = b["username"].as_str().unwrap_or("").trim().to_string();
    let p = b["password"].as_str().unwrap_or("");
    let stored = admin_pass_hash(&app);
    let name_ok = util::ct_eq(&u, &admin_user(&app)) && !stored.is_empty();
    let ok = password_ok(if name_ok { &stored } else { DUMMY_HASH }, p).await && name_ok;
    if !ok {
        // already counted as wrong by begin_try
        log_login(&app, &u, &ip, "password", false);
        tokio::time::sleep(std::time::Duration::from_millis(900)).await;
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "invalid username or password"})),
        )
            .into_response();
    }
    undo_fail(&app, &ip);
    if app.db.on("totp_on") {
        let otp = b["otp"].as_str().unwrap_or("");
        if otp.is_empty() {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": "2FA code required", "need_otp": true})),
            )
                .into_response();
        }
        if totp_locked() {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                Json(
                    json!({"error": "too many wrong 2FA codes, wait 10 minutes", "need_otp": true}),
                ),
            )
                .into_response();
        }
        if !totp_fresh(&app, &app.db.get("totp_secret"), otp) {
            fail(&app, &ip);
            totp_failed();
            log_login(&app, &u, &ip, "totp", false);
            // the same wait as a wrong password: the answer time tells nothing
            tokio::time::sleep(std::time::Duration::from_millis(900)).await;
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": "wrong 2FA code", "need_otp": true})),
            )
                .into_response();
        }
    }
    // an old hash (salted SHA-256, or fewer PBKDF2 rounds) is rewritten with today's rounds
    if util::needs_rehash(&stored) {
        let pw = p.to_string();
        match tokio::task::spawn_blocking(move || util::hash_password(&pw)).await {
            Ok(h) => app.db.set("admin_pass", &h),
            Err(e) => eprintln!("login: the password hash could not be upgraded: {}", e),
        }
    }
    app.login_fails
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&util::limit_key(&ip));
    let t = rand_token(48);
    let hours: i64 = app
        .db
        .get("session_hours")
        .parse::<i64>()
        .unwrap_or(24)
        .clamp(1, 24 * 90);
    let id = rand_token(8).to_lowercase();
    // a session that was not saved is no login: the token would be refused at once
    if let Err(e) = app.db.exec(
        "INSERT INTO sessions(id,hash,username,ip,ua,created,last_seen,expires) VALUES(?1,?2,?3,?4,?5,?6,?6,?7)",
        &[&id, &sha256_hex(&t), &u, &ip, &user_agent(&h), &now(), &(now() + hours * 3600)],
    ) {
        eprintln!("login: the session was not saved: {}", e);
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": "the session could not be saved"}))).into_response();
    }
    if let Err(e) = app.db.exec(
        "DELETE FROM sessions WHERE expires<?1 OR last_seen<?2",
        &[&now(), &(now() - idle_limit(&app))],
    ) {
        eprintln!("login: old sessions not removed: {}", e);
    }
    log_login(
        &app,
        &u,
        &ip,
        if app.db.on("totp_on") {
            "password+2fa"
        } else {
            "password"
        },
        true,
    );
    // 3.68: the admin page gets the session as an HttpOnly cookie only; a script that logs in on purpose
    // (`X-Kanki-Token-Login: 1`) still gets it in the answer
    let cookie = session_cookie(&t, hours * 3600);
    let body = if h.get("x-kanki-token-login").and_then(|v| v.to_str().ok()) == Some("1") {
        json!({ "ok": true, "token": t })
    } else {
        json!({ "ok": true })
    };
    ([(header::SET_COOKIE, cookie)], Json(body)).into_response()
}

pub(super) async fn logout(State(app): St, h: HeaderMap) -> Response {
    let t = bearer(&h);
    if !t.is_empty() {
        if let Err(e) = app
            .db
            .exec("DELETE FROM sessions WHERE hash=?1", &[&sha256_hex(&t)])
        {
            eprintln!("logout: the session was not removed: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "the session could not be ended"})),
            )
                .into_response();
        }
    }
    (
        [(header::SET_COOKIE, session_cookie("", 0))],
        Json(json!({"ok": true})),
    )
        .into_response()
}
