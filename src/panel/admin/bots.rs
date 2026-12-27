//! The two bots: connected, tested, paused
use super::*;

pub(super) async fn bot_get(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    let t = crate::bot::bot_token(&app);
    let alive = app.bot_alive.load(Ordering::Relaxed);
    Json(json!({
        "token_set": !t.is_empty(), "token_masked": mask(&t), "admins": crate::bot::bot_admins_raw(&app),
        "paused": app.db.on("bot_paused"), "online": !t.is_empty() && crate::util::now() - alive < 120,
        "username": app.db.get("bot_username"), "name": app.db.get("bot_name"),
        // another program polls the same bot (an old panel still running): Telegram answered 409
        "conflict": crate::util::now() - app.db.get("bot_conflict").parse::<i64>().unwrap_or(0) < 300,
        // why Telegram refuses the bot right now ("" = it works)
        "error": app.db.get("bot_poll_error"),
        // the report bot (alerts and backups, its own token)
        "mon_set": !crate::monitor::mon_token(&app).is_empty(), "mon_masked": mask(&crate::monitor::mon_token(&app)),
        "mon_admins": app.db.get("mon_admins"), "mon_username": app.db.get("mon_username"),
        "mon_paused": app.db.on(crate::monitor::PAUSED),
        "mon_online": crate::util::now() - app.db.get("mon_alive").parse::<i64>().unwrap_or(0) < 120, "mon_error": app.db.get("mon_error"),
    })).into_response()
}

/// A Telegram bot token as BotFather gives it (`<bot id>:<secret>`): nothing else ever goes into an API path
pub fn valid_bot_token(t: &str) -> bool {
    match t.split_once(':') {
        Some((id, key)) => {
            !id.is_empty()
                && id.len() <= 20
                && id.bytes().all(|c| c.is_ascii_digit())
                && (20..=100).contains(&key.len())
                && key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        }
        None => false,
    }
}

/// Telegram user ids, comma separated (empty = none); the list as it is saved
pub fn admin_ids(a: &str) -> Result<String, String> {
    let ids: Vec<&str> = a
        .split(',')
        .map(|x| x.trim())
        .filter(|x| !x.is_empty())
        .collect();
    if ids.len() > 50 || !ids.iter().all(|x| x.parse::<i64>().is_ok_and(|v| v > 0)) {
        return Err("Admin IDs are numbers, comma separated".into());
    }
    Ok(ids.join(","))
}

pub(super) async fn bot_put(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "settings");
    // the bot token and the bot admins can make users: an API token cannot change them
    let sensitive = b["token"]
        .as_str()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        || b["admins"].is_string()
        || b["mon_token"].is_string()
        || b["mon_admins"].is_string()
        || b["mon_clear"].as_bool() == Some(true);
    if sensitive {
        if let Err(r) = crate::auth::check_session(&app, &h) {
            return r;
        }
    }
    // everything is checked before anything is written: a refused field leaves every setting as it was
    let token = b["token"]
        .as_str()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let mon_token = b["mon_token"]
        .as_str()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    for t in token.iter().chain(mon_token.iter()) {
        if !valid_bot_token(t) {
            return err(
                StatusCode::BAD_REQUEST,
                "This is not a bot token (BotFather gives 123456:ABC...)",
            );
        }
    }
    let admins = match b["admins"].as_str().map(admin_ids).transpose() {
        Ok(a) => a,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    let mon_admins = match b["mon_admins"].as_str().map(admin_ids).transpose() {
        Ok(a) => a,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    if mon_token.is_some_and(|t| t == crate::bot::bot_token(&app) || token == Some(t)) {
        return err(
            StatusCode::BAD_REQUEST,
            "The report bot needs a different bot from the sales bot",
        );
    }
    let me = match token {
        Some(t) if t != crate::bot::bot_token(&app) => match tg_get_me(&app, t).await {
            Some(me) => Some((t, me)),
            None => return err(StatusCode::BAD_REQUEST, "Telegram rejected this token"),
        },
        _ => None,
    };
    let mon_me = match mon_token {
        Some(t) if t != app.db.get("mon_token") => match tg_get_me(&app, t).await {
            Some(me) => Some((t, me)),
            None => return err(StatusCode::BAD_REQUEST, "Telegram rejected this token"),
        },
        _ => None,
    };
    let mut changed = false;
    let mut put = |k: &str, v: &str| {
        if app.db.get(k) != v {
            app.db.set(k, v);
            changed = true;
        }
    };
    if let Some((t, me)) = &me {
        put("bot_token", t);
        put("bot_username", me["username"].as_str().unwrap_or(""));
        put("bot_name", me["first_name"].as_str().unwrap_or(""));
    }
    if let Some(a) = &admins {
        put("bot_admins", a);
    }
    // the report bot: a token of its own (never the sales bot's), its admins, or off
    if let Some((t, me)) = &mon_me {
        put("mon_token", t);
        put("mon_username", me["username"].as_str().unwrap_or(""));
    }
    if let Some(a) = &mon_admins {
        put("mon_admins", a);
    }
    if b["mon_clear"].as_bool() == Some(true) {
        put("mon_token", "");
        put("mon_username", "");
        put("mon_alive", "");
        put(crate::monitor::PAUSED, "0");
    }
    // the bots read these at start: the panel restarts only when one of them changed
    if changed {
        restart_self();
    }
    Json(json!({"ok": true, "restarted": changed})).into_response()
}

#[cfg(test)]
pub(crate) async fn bot_put_for_test(app: std::sync::Arc<App>, h: HeaderMap, b: Value) -> Response {
    bot_put(State(app), h, Json(b)).await
}

pub(super) async fn bot_delete(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    // removing the sales bot stops every sale: a login, never an API token
    if let Err(r) = crate::auth::check_session(&app, &h) {
        return r;
    }
    if crate::bot::bot_token(&app).is_empty() {
        return Json(json!({"ok": true, "restarted": false})).into_response();
    }
    app.db.set("bot_token", "");
    app.db.set("bot_username", "");
    app.db.set("bot_name", "");
    restart_self();
    Json(json!({"ok": true})).into_response()
}

pub async fn tg_get_me(app: &App, token: &str) -> Option<Value> {
    if !valid_bot_token(token) {
        return None;
    }
    let r = app
        .http
        .get(format!("https://api.telegram.org/bot{}/getMe", token))
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .ok()?;
    let b = crate::util::body_capped(r, 64 << 10).await.ok()?;
    let v: Value = serde_json::from_slice(&b).ok()?;
    if v["ok"].as_bool() == Some(true) {
        Some(v["result"].clone())
    } else {
        None
    }
}

/// Which bot a test or a pause is for: `?bot=mon` the report bot, without it the sales bot
fn for_report_bot(q: &HashMap<String, String>) -> Result<bool, Response> {
    match q.get("bot").map(String::as_str) {
        None | Some("sales") => Ok(false),
        Some("mon") => Ok(true),
        Some(_) => Err(err(StatusCode::BAD_REQUEST, "unknown bot")),
    }
}

pub(super) async fn bot_test(
    State(app): St,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    guard!(app, h, "settings");
    let t = match for_report_bot(&q) {
        Ok(true) => crate::monitor::mon_token(&app),
        Ok(false) => crate::bot::bot_token(&app),
        Err(r) => return r,
    };
    if t.is_empty() {
        return err(StatusCode::BAD_REQUEST, "no bot token");
    }
    match tg_get_me(&app, &t).await {
        Some(me) => Json(json!({"ok": true, "username": me["username"], "name": me["first_name"]}))
            .into_response(),
        None => Json(json!({"ok": false, "error": "cannot reach Telegram or token invalid"}))
            .into_response(),
    }
}

pub(super) async fn bot_pause(
    State(app): St,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    guard!(app, h, "settings");
    let key = match for_report_bot(&q) {
        Ok(true) => crate::monitor::PAUSED,
        Ok(false) => "bot_paused",
        Err(r) => return r,
    };
    let v = if app.db.on(key) { "0" } else { "1" };
    app.db.set(key, v);
    Json(json!({"ok": true, "paused": v == "1"})).into_response()
}
