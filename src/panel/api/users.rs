//! Accounts: the list, trials, a new one, a change, an action on one or on many
use super::*;

/// What an account's JSON needs beside its own row
pub struct UserViewCtx {
    /// `sub_origin`
    origin: String,
    after_limit: HashMap<String, Value>,
    devices: HashMap<i64, Vec<Value>>,
    live: crate::live::Snapshot,
}

impl UserViewCtx {
    /// For a list: each of them is read once, not once per account
    pub fn of_all(app: &App) -> UserViewCtx {
        Self::with_devices(app, crate::devices::all_by_user(app))
    }

    /// For one account
    fn of_one(app: &App, uid: i64) -> UserViewCtx {
        Self::with_devices(app, HashMap::from([(uid, crate::devices::of(app, uid))]))
    }

    fn with_devices(app: &App, devices: HashMap<i64, Vec<Value>>) -> UserViewCtx {
        UserViewCtx {
            origin: sub_origin(app),
            after_limit: crate::sync::after_limit_all(app),
            devices,
            live: crate::live::snapshot(app),
        }
    }
}

pub fn user_json(app: &App, u: &User) -> Value {
    user_json_with(u, &UserViewCtx::of_one(app, u.id))
}

/// `user_json` of each of `us`
pub fn users_json(app: &App, us: &[User]) -> Vec<Value> {
    if let [u] = us {
        return vec![user_json(app, u)];
    }
    let ctx = UserViewCtx::of_all(app);
    us.iter().map(|u| user_json_with(u, &ctx)).collect()
}

pub fn user_json_with(u: &User, ctx: &UserViewCtx) -> Value {
    json!({
        "id": u.id, "username": u.username, "subscription_id": u.code, "code": u.sub_code(),
        // the account page and subscription (the hashed form, never the code); none for a Kanki VPN account, which has
        // only its activation code
        "link": if u.shows_v2() || u.shows_wg() { account_link_at(&ctx.origin, u) } else { String::new() },
        "traffic_limit_gb": u.limit_gb, "traffic_used_gb": (u.used_gb() * 100.0).round() / 100.0, "used_bytes": u.used_bytes,
        "expires_at": iso(u.expires_at), "expires_ts": u.expires_at,
        "max_connections": u.max_conn, "online_connections": u.online, "enabled": u.enabled,
        "status": u.status(), "protocols": u.protocols, "nodes": u.nodes, "notes": u.notes, "tier": u.tier().as_str(), "strict": u.strict,
        "tg_id": u.tg_id, "created_at": iso(u.created_at), "last_seen_at": iso(u.last_seen), "last_seen_ts": u.last_seen,
        // connected right now: [{ "p": protocol, "s": server }]
        "live": ctx.live.of(u.id),
        "after_limit": ctx.after_limit.get(&u.id.to_string()),
        // devices and apps that read the subscription: [{ id, kanki, kind: pc | mobile, app, ip, first, last }]
        "devices": ctx.devices.get(&u.id).map_or(&[][..], |d| d),
    })
}

pub(super) async fn overview(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "users:read");
    off_workers("the numbers of the dashboard", move || overview_of(&app)).await
}

fn overview_of(app: &App) -> Response {
    // 3.77: free trials (bot and app) are never counted with the customers; they have their own number
    let (trials, us): (Vec<User>, Vec<User>) = app.db.users().into_iter().partition(is_trial);
    let nodes = app.db.nodes();
    let sales = {
        let r = crate::bot::revenue(&app.db);
        (r.count, r.toman())
    };
    // 3.77.1: only orders that need the admin (a receipt to approve, a payment that came short or late); a purchase the
    // customer opened and never paid is not the admin's business (it goes by itself)
    let pending: i64 = app.db.with(|c| {
        c.query_row(
            "SELECT COUNT(*) FROM orders WHERE status='pending'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0)
    });
    let by = |l: &[User]| -> HashMap<&str, usize> {
        USER_PROTOS
            .iter()
            .map(|p| (*p, l.iter().filter(|u| u.has_proto(p)).count()))
            .collect()
    };
    let (protos, trial_protos) = (by(&us), by(&trials));
    // online: a VPN session, or Xray use right now
    let live = crate::live::snapshot(app);
    let online = us.iter().filter(|u| u.online > 0 || live.has(u.id)).count();
    Json(json!({
        "users": us.len(), "active": us.iter().filter(|u| u.active()).count(),
        "online": online, "offline": us.len() - online,
        "traffic_gb": (us.iter().map(|u| u.used_gb()).sum::<f64>() * 10.0).round() / 10.0,
        "expired": us.iter().filter(|u| u.enabled && (u.expired() || u.over_quota())).count(),
        "disabled": us.iter().filter(|u| !u.enabled).count(),
        "nodes": nodes.len(), "nodes_online": nodes.iter().filter(|n| n.online).count(),
        "sales": sales.0, "revenue": sales.1, "pending_orders": pending, "protocols": protos, "trials": trials.len(), "trial_protocols": trial_protos,
    })).into_response()
}

/// A free trial: kept apart from the customers everywhere in the panel
pub fn is_trial(u: &User) -> bool {
    u.notes == "trial"
}

/// The customers: every account of every core in one list, never a free trial (those are under `/api/trials`)
pub(super) async fn users_list(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "users:read");
    off_workers("the list of users", move || {
        let mut us = app.db.users();
        us.retain(|u| !is_trial(u));
        Json(users_json(&app, &us)).into_response()
    })
    .await
}

/// An answer made off the async workers: thousands of accounts are read and written out in one go, and no other request
/// waits for that
pub(super) async fn off_workers<F>(what: &'static str, make: F) -> Response
where
    F: FnOnce() -> Response + Send + 'static,
{
    #[cfg(test)]
    let make = crate::tunnelapi::test_carried(make);
    tokio::task::spawn_blocking(make).await.unwrap_or_else(|e| {
        eprintln!("panel: {}: not made: {}", what, e);
        err(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("{} could not be made: try again", what),
        )
    })
}

/// GET /api/trials: the free trials alone, newest first, with the seconds left
pub(super) async fn trials_list(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "users:read");
    off_workers("the list of trials", move || trials_of(&app)).await
}

fn trials_of(app: &App) -> Response {
    let t = now();
    let live = crate::live::snapshot(app);
    let all = app.db.users();
    let mut list: Vec<&User> = all.iter().filter(|u| is_trial(u)).collect();
    list.sort_by_key(|u| std::cmp::Reverse(u.id));
    let v: Vec<Value> = list.into_iter().map(|u| {
        json!({
            "id": u.id, "username": u.username, "source": if u.tg_id != 0 { "bot" } else { "panel" }, "tier": u.tier().as_str(),
            "tg_id": u.tg_id, "quota_mb": (u.limit_gb * 1024.0).round(), "used_mb": (u.used_gb() * 1024.0 * 10.0).round() / 10.0,
            "expires_ts": u.expires_at, "left_s": if u.expires_at > 0 { (u.expires_at - t).max(0) } else { 0 },
            "status": u.status(), "online": u.online > 0 || live.has(u.id),
            "created_ts": u.created_at,
        })
    }).collect();
    Json(json!({ "trials": v })).into_response()
}

/// DELETE /api/trials/:id: removes one free trial now (a customer's account is never removed here)
pub(super) async fn trials_delete(State(app): St, h: HeaderMap, Path(id): Path<i64>) -> Response {
    guard!(app, h, "users:write");
    match app.db.user(id) {
        Some(u) if is_trial(&u) => {
            if let Err(e) = delete_user(&app, id) {
                return err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("the trial was not removed: {}", e),
                );
            }
            let a = app.clone();
            tokio::spawn(async move { crate::sync::sync_all(&a).await });
            Json(json!({ "ok": true })).into_response()
        }
        Some(_) => err(StatusCode::CONFLICT, "not a trial"),
        None => err(StatusCode::NOT_FOUND, "trial"),
    }
}

pub(super) fn list_or(v: &Value, def: &str) -> String {
    match v {
        Value::Array(a) => a
            .iter()
            .filter_map(|x| x.as_str())
            .collect::<Vec<_>>()
            .join(","),
        Value::String(s) => s.clone(),
        _ => def.to_string(),
    }
}

/// Every protocol an account can have (what the user form offers)
pub const USER_PROTOS: &[&str] = &["wg", "awg", "hy2", "xray"];

/// A typed protocol or server list as it may be saved: known names only, once each. An unknown one was
/// saved before and gave the user nothing there, without a word.
pub(super) fn checked_lists(
    app: &App,
    protos: &str,
    nodes: &str,
) -> Result<(String, String), String> {
    let clean = |s: &str| -> Vec<String> {
        let mut v: Vec<String> = vec![];
        for x in s.split(',').map(|x| x.trim()).filter(|x| !x.is_empty()) {
            if !v.iter().any(|y| y == x) {
                v.push(x.to_string());
            }
        }
        v
    };
    let ps = clean(protos);
    if let Some(bad) = ps.iter().find(|p| !USER_PROTOS.contains(&p.as_str())) {
        return Err(format!("unknown protocol: {}", bad));
    }
    let mut ns = clean(nodes);
    if !ns.is_empty() {
        let all = app.db.nodes();
        if let Some(bad) = ns.iter().find(|n| !all.iter().any(|x| &x.id == *n)) {
            return Err(format!("unknown server: {}", bad));
        }
        // (3.58.1) a server whose VPN serves nobody (an Iran relay, the panel without VPN) is never given to a
        // user: it is left out of the list; a list of only such servers is refused (empty would mean "all")
        let serving = |id: &String| all.iter().any(|x| &x.id == id && x.enabled);
        if !ns.iter().any(serving) {
            return Err("these servers serve no user (VPN off): choose a VPN server, or leave the list empty for all".into());
        }
        ns.retain(serving);
    }
    Ok((ps.join(","), ns.join(",")))
}

pub(super) fn num(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

/// Days and GB typed in are kept to sane sizes (100 years, 1 PB), so `days * 86400` never overflows
pub(super) const MAX_DAYS: f64 = 36500.0;

pub(super) const MAX_GB: f64 = 1_000_000.0;

pub(super) fn days_of(d: f64) -> i64 {
    d.clamp(-MAX_DAYS, MAX_DAYS) as i64
}

pub(super) fn gb_of(g: f64) -> f64 {
    if g.is_nan() {
        0.0
    } else {
        g.clamp(-MAX_GB, MAX_GB)
    }
}

pub(super) async fn users_create(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "users:write");
    let count = num(&b["count"]).unwrap_or(1.0).clamp(1.0, 200.0) as i64;
    let base = b["username"].as_str().unwrap_or("").trim().to_string();
    if !base.is_empty() && !valid_cfg_name(&base) {
        return err(StatusCode::BAD_REQUEST, NAME_ERR);
    }
    let gb = gb_of(
        num(&b["traffic_limit_gb"])
            .or_else(|| num(&b["traffic_limit"]))
            .unwrap_or(0.0),
    )
    .max(0.0);
    let days = days_of(num(&b["days"]).unwrap_or(30.0));
    // 0 = no end date; a negative number would have been read as «no end» too
    if days < 0 {
        return err(
            StatusCode::BAD_REQUEST,
            "the days must be 0 (no end) or more",
        );
    }
    let conns = num(&b["max_connections"]).unwrap_or(1.0).max(0.0) as i64;
    // the panel's default list is not the admin's typing: a name it no longer knows is left out, not refused
    let tier = match tier_field(&b) {
        Ok(t) => t,
        Err(r) => return r,
    };
    // 3.70: the tier decides the protocols. No tier and no protocols: the «New user» default tier (setting
    // `default_tier`) with exactly its protocols, never every core; protocols without a tier: the tier they make.
    let typed_protos = list_or(&b["protocols"], "");
    let nodes = list_or(&b["nodes"], "");
    let (typed_protos, nodes) = match checked_lists(&app, &typed_protos, &nodes) {
        Ok(x) => x,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    let tier = match tier {
        Some(t) => t,
        None if !typed_protos.is_empty() => crate::db::tier_of_protocols(&typed_protos),
        None => crate::access::Tier::parse(&app.db.get("default_tier"))
            .unwrap_or(crate::access::Tier::Vip),
    };
    let protos = if typed_protos.is_empty() {
        app.db.service_protocols(tier.service())
    } else {
        typed_protos
    };
    let outside = tier.strict_outside(&protos);
    if !outside.is_empty() {
        return err(
            StatusCode::BAD_REQUEST,
            &format!("outside the {} tier: {}", tier.as_str(), outside.join(", ")),
        );
    }
    let tier = Some(tier);
    let notes = b["notes"].as_str().unwrap_or("");
    let tg = b["tg_id"].as_i64().unwrap_or(0);
    // a date typed in: kept to the same range as when a user is edited
    let expires_ts = b["expires_ts"]
        .as_i64()
        .map(|t| t.clamp(0, now() + days_of(MAX_DAYS) * 86400));
    let name_of = |i: i64| -> String {
        if base.is_empty() {
            "auto".to_string() // USER<n>, lowest free number
        } else if count > 1 {
            // base1, base2 … (still letters and digits only, at most 12 characters)
            let suf = (i + 1).to_string();
            format!(
                "{}{}",
                base.chars().take(12 - suf.len()).collect::<String>(),
                suf
            )
        } else {
            base.clone()
        }
    };
    // every name is checked first: a name taken half way made some users and still said «error»
    if !base.is_empty() && (0..count).any(|i| app.db.name_taken(&name_of(i), 0)) {
        return err(
            StatusCode::BAD_REQUEST,
            "this name is already used by another user",
        );
    }
    // 3.85: every account of the batch, its end date, tier and switch in ONE transaction: all are made or none
    let disabled = b["enabled"].as_bool() == Some(false);
    let made = app.db.create_users(|c| {
        let mut ids = vec![];
        for i in 0..count {
            let u = crate::db::txn::create_user(
                c,
                &name_of(i),
                gb,
                days,
                conns,
                &protos,
                &nodes,
                notes,
                tg,
            )?;
            let e = |x: rusqlite::Error| format!("user {}: {}", u.username, x);
            if let Some(ts) = expires_ts {
                c.execute(
                    "UPDATE users SET expires_at=?1 WHERE id=?2",
                    rusqlite::params![ts, u.id],
                )
                .map_err(e)?;
            }
            if let Some(t) = tier {
                c.execute(
                    "UPDATE users SET tier=?1 WHERE id=?2",
                    rusqlite::params![t.as_str(), u.id],
                )
                .map_err(e)?;
            }
            // 3.78: the form's Active / Disabled switch (made disabled = it waits for the admin)
            if disabled {
                c.execute("UPDATE users SET enabled=0 WHERE id=?1", [u.id])
                    .map_err(e)?;
            }
            ids.push(u.id);
        }
        Ok(ids)
    });
    let ids = match made {
        Ok(ids) => ids,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    let out: Vec<User> = ids.iter().filter_map(|id| app.db.user(*id)).collect();
    let out = users_json(&app, &out);
    spawn_sync(&app);
    Json(json!(out)).into_response()
}

/// The optional `tier` of a user body: None when it is not sent, 400 when it is not a known tier
pub(super) fn tier_field(b: &Value) -> Result<Option<crate::access::Tier>, Response> {
    match &b["tier"] {
        Value::Null => Ok(None),
        Value::String(s) if s.trim().is_empty() => Ok(None),
        Value::String(s) => crate::access::Tier::parse(s)
            .map(Some)
            .ok_or_else(|| err(StatusCode::BAD_REQUEST, "tier: basic, pro or vip")),
        _ => Err(err(StatusCode::BAD_REQUEST, "tier: basic, pro or vip")),
    }
}

pub(super) async fn users_update(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<i64>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "users:write");
    let Some(u) = app.db.user(id) else {
        return err(StatusCode::NOT_FOUND, "not found");
    };
    let gb = gb_of(num(&b["traffic_limit_gb"]).unwrap_or(u.limit_gb)).max(0.0);
    let exp = match b["expires_ts"].as_i64() {
        Some(t) => t.clamp(0, now() + days_of(MAX_DAYS) * 86400),
        // 0 = no end date; a negative number is a mistake, not «unlimited»
        None => match num(&b["days"]) {
            Some(d) if d > 0.0 => now() + days_of(d) * 86400,
            Some(0.0) => 0,
            Some(_) => {
                return err(
                    StatusCode::BAD_REQUEST,
                    "the days must be 0 (no end) or more",
                )
            }
            None => u.expires_at,
        },
    };
    let conns = num(&b["max_connections"])
        .map(|x| x as i64)
        .unwrap_or(u.max_conn)
        .max(0);
    let protos = if b["protocols"].is_null() {
        u.protocols.clone()
    } else {
        list_or(&b["protocols"], "")
    };
    let nodes = if b["nodes"].is_null() {
        u.nodes.clone()
    } else {
        list_or(&b["nodes"], "")
    };
    // only what was typed now is checked (an old name already saved does not block other changes)
    let typed = (
        if b["protocols"].is_null() {
            ""
        } else {
            protos.as_str()
        },
        if b["nodes"].is_null() {
            ""
        } else {
            nodes.as_str()
        },
    );
    let (protos, nodes) = match checked_lists(&app, typed.0, typed.1) {
        Ok((p, n)) => (
            if b["protocols"].is_null() {
                protos.clone()
            } else {
                p
            },
            if b["nodes"].is_null() {
                nodes.clone()
            } else {
                n
            },
        ),
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    let tier = match tier_field(&b) {
        Ok(t) => t.unwrap_or_else(|| u.tier()),
        Err(r) => return r,
    };
    // 3.70: an account has only its tier's protocols. A new tier without a list gets that tier's protocols.
    let protos = if b["protocols"].is_null() && tier != u.tier() {
        app.db.service_protocols(tier.service())
    } else {
        protos
    };
    // 3.82: a strict account (or one moved to another tier, which is a new delivery) has only its strict tier's
    // protocols; an account from before keeps its tier's wider list while it stays in that tier
    let strict = u.strict || tier != u.tier();
    let outside = if strict {
        tier.strict_outside(&protos)
    } else {
        tier.outside(&protos)
    };
    if !outside.is_empty() {
        return err(
            StatusCode::BAD_REQUEST,
            &format!("outside the {} tier: {}", tier.as_str(), outside.join(", ")),
        );
    }
    let notes = b["notes"].as_str().unwrap_or(&u.notes).to_string();
    let enabled = b["enabled"].as_bool().unwrap_or(u.enabled) as i64;
    let mut username = u.username.clone();
    if let Some(n) = b["username"]
        .as_str()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && *s != u.username)
    {
        if !valid_cfg_name(n) {
            return err(StatusCode::BAD_REQUEST, NAME_ERR);
        }
        if app.db.name_taken(n, id) {
            return err(
                StatusCode::BAD_REQUEST,
                "this name is already used by another user",
            );
        }
        username = n.to_string();
    }
    // a trial that gets more time or data from the admin is not a trial any more (it must not be deleted when it ends)
    let changed_credit = exp != u.expires_at || (gb - u.limit_gb).abs() > f64::EPSILON;
    // quick add (days / GB) on top of the saved values
    let add_days = days_of(num(&b["add_days"]).unwrap_or(0.0));
    let add_gb = gb_of(num(&b["add_gb"]).unwrap_or(0.0));
    // 3.85: the edit, the quick add and the trial's promotion in ONE transaction (the strict flag as decided above)
    let r = app.db.immediate(|c| {
        c.execute(
            "UPDATE users SET username=?1, limit_gb=?2, expires_at=?3, max_conn=?4, protocols=?5, nodes=?6, notes=?7, enabled=?8, warned=0, tier=?10, strict=?11 WHERE id=?9",
            rusqlite::params![username, gb, exp, conns, protos, nodes, notes, enabled, id, tier.as_str(), strict as i64],
        ).map_err(|e| e.to_string())?;
        if add_days > 0 || add_gb > 0.0 {
            crate::db::txn::extend(c, id, add_days, add_gb)?;
        }
        if add_days > 0 || add_gb > 0.0 || changed_credit {
            crate::db::txn::promote_trial(c, id)?;
        }
        Ok(())
    });
    if let Err(e) = r {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    spawn_sync(&app);
    Json(user_json(&app, &app.db.user(id).unwrap_or(u))).into_response()
}

/// Removes a user everywhere: the database rows and the Xray inbounds limited to it (its number is
/// given to the next new user)
pub fn delete_user(app: &App, id: i64) -> Result<(), String> {
    app.db.delete_user(id)?;
    app.devices.forget(id);
    crate::xray::panel::forget_user(app, id);
    Ok(())
}

pub(super) async fn users_delete(State(app): St, h: HeaderMap, Path(id): Path<i64>) -> Response {
    guard!(app, h, "users:write");
    if let Err(e) = delete_user(&app, id) {
        return err(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("the user was not removed: {}", e),
        );
    }
    spawn_sync(&app);
    Json(json!({ "ok": true })).into_response()
}

/// What a user action may be (the bulk route checks it before it changes anyone)
pub const USER_ACTIONS: [&str; 10] = [
    "extend",
    "reset",
    "reset-traffic",
    "toggle",
    "freeze",
    "enable",
    "disable",
    "regen",
    "delete",
    "upgrade",
];

/// Whether `action` with its body can run at all, before any user is touched
pub fn check_user_action(action: &str, b: &Value) -> Result<(), String> {
    if !USER_ACTIONS.contains(&action) {
        return Err("unknown action".into());
    }
    if action == "upgrade"
        && !b["tier"].is_null()
        && b["tier"]
            .as_str()
            .and_then(crate::access::Tier::parse)
            .is_none()
    {
        return Err("unknown tier".into());
    }
    Ok(())
}

pub fn user_action(app: &App, id: i64, action: &str, b: &Value) -> Result<(), String> {
    check_user_action(action, b)?;
    match action {
        "extend" => app
            .db
            .extend(
                id,
                days_of(num(&b["days"]).unwrap_or(0.0)),
                gb_of(num(&b["gb"]).unwrap_or(0.0)),
            )
            .map(|_| app.db.promote_trial(id)),
        "reset" | "reset-traffic" => app
            .db
            .exec(
                "UPDATE users SET used_bytes=0, warned=0 WHERE id=?1",
                &[&id],
            )
            .map(|_| ()),
        "toggle" | "freeze" => app
            .db
            .exec("UPDATE users SET enabled=1-enabled WHERE id=?1", &[&id])
            .map(|_| ()),
        "enable" => app
            .db
            .exec("UPDATE users SET enabled=1 WHERE id=?1", &[&id])
            .map(|_| ()),
        "disable" => app
            .db
            .exec("UPDATE users SET enabled=0 WHERE id=?1", &[&id])
            .map(|_| ()),
        // 3.69: a new code of 39 digits, keyed credentials from now on (`creds`), new keys and device list, in one
        // transaction
        "regen" => app
            .db
            .immediate(|c| crate::db::txn::regen(c, id))
            .map(|()| app.devices.forget(id)),
        "delete" => delete_user(app, id),
        // 3.70: v2ray / gaming -> vip on the same account (same id, code, volume and end date)
        "upgrade" => {
            let to = b["tier"]
                .as_str()
                .and_then(crate::access::Tier::parse)
                .unwrap_or(crate::access::Tier::Vip);
            let add = app.db.service_protocols(to.service());
            app.db
                .immediate(|c| crate::db::txn::upgrade_tier(c, id, to, &add))
                .map(|_| ())
        }
        _ => Err("unknown action".into()),
    }
}

pub(super) async fn users_action(
    State(app): St,
    h: HeaderMap,
    Path((id, action)): Path<(i64, String)>,
    body: Option<Json<Value>>,
) -> Response {
    guard!(app, h, "users:write");
    let b = body.map(|j| j.0).unwrap_or(Value::Null);
    if let Err(e) = user_action(&app, id, &action, &b) {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    spawn_sync(&app);
    match app.db.user(id) {
        Some(u) => Json(user_json(&app, &u)).into_response(),
        None => Json(json!({"ok": true})).into_response(),
    }
}

/// Ticks (or unticks) a protocol that is not tied to a VPN node (Xray) for every user.
/// Their servers take the new user list on their next report, within a few seconds.
pub(super) async fn proto_all(
    State(app): St,
    h: HeaderMap,
    Path((proto, action)): Path<(String, String)>,
) -> Response {
    guard!(app, h, "users:write");
    if !USER_PROTOS.contains(&proto.as_str()) {
        return err(StatusCode::BAD_REQUEST, "unknown protocol");
    }
    let add = match action.as_str() {
        "assign-all" => true,
        "unassign-all" => false,
        _ => return err(StatusCode::BAD_REQUEST, "unknown action"),
    };
    let changed = match app.db.proto_all(&proto, add) {
        Ok(n) => n,
        Err(e) => {
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("nothing was changed: {}", e),
            )
        }
    };
    spawn_sync(&app);
    Json(json!({ "ok": true, "changed": changed })).into_response()
}

/// GET /api/users/:id/amnezia/:platform (i, a, w): the AmneziaVPN backup file of a user
pub(super) async fn users_amnezia(
    State(app): St,
    h: HeaderMap,
    Path((id, platform)): Path<(i64, String)>,
) -> Response {
    guard!(app, h, "users:read");
    let Some(plat) = crate::amnezia::platform(&platform) else {
        return err(StatusCode::BAD_REQUEST, "platform: i, a or w");
    };
    let Some(u) = app.db.user(id) else {
        return err(StatusCode::NOT_FOUND, "user");
    };
    let Some(body) = crate::amnezia::backup(&amnezia_configs(&app, &u).await, plat) else {
        return err(
            StatusCode::NOT_FOUND,
            "this user has no WireGuard or AmneziaWG config",
        );
    };
    let name = crate::amnezia::file_name(&u.username);
    (
        [
            (
                header::CONTENT_TYPE,
                "application/json; charset=utf-8".to_string(),
            ),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", name),
            ),
        ],
        body,
    )
        .into_response()
}
