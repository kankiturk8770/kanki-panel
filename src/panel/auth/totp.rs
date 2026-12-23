//! The two-step login
use super::*;

/// Wrong 2FA codes from everywhere together (3.68): after 10 in 10 minutes no code is checked until the window
/// passes, so many addresses together cannot try the million codes either
pub(super) const TOTP_FAILS: (u32, i64) = (10, 600);

pub(super) fn totp_locked() -> bool {
    crate::limit::over("totp_all", "all", TOTP_FAILS.0, TOTP_FAILS.1)
}

pub(super) fn totp_failed() {
    crate::limit::hit("totp_all", "all", TOTP_FAILS.0, TOTP_FAILS.1);
}

/// Checks a 2FA code and remembers its 30s step: the same code (or an older one) is not accepted twice.
pub(super) fn totp_fresh(app: &App, secret: &str, code: &str) -> bool {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _g = L.lock().unwrap_or_else(|e| e.into_inner());
    let Some(step) = util::totp_step(secret, code, now()) else {
        return false;
    };
    let last: u64 = app.db.get("totp_last_step").parse().unwrap_or(0);
    if !step_is_new(step, last) {
        return false;
    }
    app.db.set("totp_last_step", &step.to_string());
    true
}

pub(super) fn step_is_new(step: u64, last: u64) -> bool {
    step > last
}

/// How long a 2FA secret waits to be confirmed (3.68)
pub(super) const TOTP_PENDING_SECS: i64 = 600;

pub(super) async fn totp_setup(State(app): St, h: HeaderMap, b: Option<Json<Value>>) -> Response {
    if let Err(r) = check_session_open(&app, &h) {
        return r;
    }
    let b = b.map(|x| x.0).unwrap_or(Value::Null);
    if let Err(r) = step_up(&app, &h, &b).await {
        return r;
    }
    // a new secret only after the current one is turned off with its own code
    if app.db.on("totp_on") {
        return bad("2FA is already on; turn it off with its code first");
    }
    let secret = util::totp_secret();
    app.db.set("totp_pending", &secret);
    app.db.set("totp_pending_at", &now().to_string());
    let label = format!("{}:{}", app.db.get("panel_name"), admin_user(&app));
    let uri = format!(
        "otpauth://totp/{}?secret={}&issuer={}&digits=6&period=30",
        util::pct(&label),
        secret,
        util::pct(&app.db.get("panel_name"))
    );
    Json(json!({"secret": secret, "uri": uri, "qr": util::qr_svg(&uri).unwrap_or_default()}))
        .into_response()
}

pub(super) async fn totp_enable(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    if let Err(r) = check_session_open(&app, &h) {
        return r;
    }
    if app.db.on("totp_on") {
        return bad("2FA is already on; turn it off with its code first");
    }
    let pending = app.db.get("totp_pending");
    if pending.is_empty() {
        return bad("start setup first");
    }
    // 3.68: a secret waits 10 minutes to be confirmed, then setup starts again
    let at: i64 = app.db.get("totp_pending_at").parse().unwrap_or(0);
    if now() - at > TOTP_PENDING_SECS {
        app.db.set("totp_pending", "");
        return bad("the setup took longer than 10 minutes: start it again");
    }
    if totp_locked() {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": "too many wrong 2FA codes, wait 10 minutes"})),
        )
            .into_response();
    }
    // the code that turns 2FA on is used up (its 30-second step cannot log in afterwards)
    if !totp_fresh(&app, &pending, b["code"].as_str().unwrap_or("")) {
        totp_failed();
        return bad("wrong code, check your phone clock");
    }
    app.db.set("totp_secret", &pending);
    app.db.set("totp_pending", "");
    app.db.set("totp_pending_at", "");
    app.db.set("totp_on", "1");
    Json(json!({"ok": true})).into_response()
}

pub(super) async fn totp_disable(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    if let Err(r) = check_session(&app, &h) {
        return r;
    }
    if app.db.on("force_2fa") {
        return bad("2FA is enforced by policy; turn enforcement off first");
    }
    if let Err(r) = step_up(&app, &h, &b).await {
        return r;
    }
    if totp_locked() {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": "too many wrong 2FA codes, wait 10 minutes"})),
        )
            .into_response();
    }
    if app.db.on("totp_on")
        && !totp_fresh(
            &app,
            &app.db.get("totp_secret"),
            b["code"].as_str().unwrap_or(""),
        )
    {
        totp_failed();
        return bad("wrong code");
    }
    app.db.set("totp_on", "0");
    app.db.set("totp_secret", "");
    Json(json!({"ok": true})).into_response()
}
