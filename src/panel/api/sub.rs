//! The subscription: every form of an account's link, for a browser and for an app
use super::*;

/// GET /sub/:code/v2all: every V2Ray link of the account (every country), one a line — plain `vless://` / `hy2://` /
/// … URIs, never JSON or base64 — the page's «کپی همه کانفیگ‌ها»: pasted once, a V2Ray client imports them all. The
/// account's tier and server tags decide which servers are in it (`user_nodes`, as every other builder).
pub(super) async fn sub_v2_all(State(app): St, Path(code): Path<String>) -> Response {
    let u = match sub_user(&app, &code) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let all: Vec<String> = v2_list(&app, &u).into_iter().map(|x| x.1).collect();
    if all.is_empty() {
        return (StatusCode::NOT_FOUND, "no V2Ray config").into_response();
    }
    (
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        all.join("\n"),
    )
        .into_response()
}

/// The `i`-th V2Ray link of the account, as the page lists them
pub(super) fn v2_nth(app: &App, code: &str, i: usize) -> Result<String, Response> {
    let u = sub_user(app, code)?;
    v2_list(app, &u)
        .into_iter()
        .nth(i)
        .map(|x| x.1)
        .ok_or_else(|| (StatusCode::NOT_FOUND, "not found").into_response())
}

/// GET /sub/:code/v2l/:i: one V2Ray config of the page (its «copy»; the links are never in the page itself)
pub(super) async fn sub_v2_one(State(app): St, Path((code, i)): Path<(String, usize)>) -> Response {
    match v2_nth(&app, &code, i) {
        Ok(l) => (
            [
                (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            l,
        )
            .into_response(),
        Err(r) => r,
    }
}

/// GET /sub/:code/v2l/:i/qr: the same config as a QR code
pub(super) async fn sub_v2_one_qr(
    State(app): St,
    Path((code, i)): Path<(String, usize)>,
) -> Response {
    match v2_nth(&app, &code, i).map(|l| util::qr_svg(&l)) {
        Ok(Some(svg)) => (
            [
                (header::CONTENT_TYPE, "image/svg+xml".to_string()),
                (header::CACHE_CONTROL, "no-store".to_string()),
            ],
            svg,
        )
            .into_response(),
        Ok(None) => (StatusCode::PAYLOAD_TOO_LARGE, "too large for a QR code").into_response(),
        Err(r) => r,
    }
}

/// GET /sub/:code/qr: the QR code of the account's one subscription link (the page's «QR»)
pub(super) async fn sub_link_qr(State(app): St, Path(code): Path<String>) -> Response {
    let u = match sub_user(&app, &code) {
        Ok(u) => u,
        Err(r) => return r,
    };
    match util::qr_svg(&account_link(&app, &u)) {
        Some(svg) => (
            [
                (header::CONTENT_TYPE, "image/svg+xml".to_string()),
                (header::CACHE_CONTROL, "no-store".to_string()),
            ],
            svg,
        )
            .into_response(),
        None => (StatusCode::PAYLOAD_TOO_LARGE, "too large for a QR code").into_response(),
    }
}

/// GET /sub/:code/amnezia/:platform (i, a, w): the AmneziaVPN backup of the account («🇮🇷→🇩🇪 AWG» names inside)
pub(super) async fn sub_amnezia(
    State(app): St,
    Path((code, platform)): Path<(String, String)>,
) -> Response {
    let u = match sub_user(&app, &code) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let Some(plat) = crate::amnezia::platform(&platform) else {
        return err(StatusCode::BAD_REQUEST, "platform: i, a or w");
    };
    let Some(body) = crate::amnezia::backup(&amnezia_configs(&app, &u).await, plat) else {
        return err(StatusCode::NOT_FOUND, "no config for AmneziaVPN");
    };
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!(
                    "attachment; filename=\"{}\"",
                    crate::amnezia::file_name(&u.username)
                ),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        body,
    )
        .into_response()
}

/// QR code of the combined subscription link (Hysteria2 + Xray) for v2rayNG / V2Box
pub(super) async fn sub_v2_qr(State(app): St, Path(code): Path<String>) -> Response {
    let u = match sub_user(&app, &code) {
        Ok(u) => u,
        Err(r) => return r,
    };
    if !(u.has_proto("xray") || u.has_proto("hy2")) {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    match util::qr_svg(&account_link(&app, &u)) {
        Some(svg) => (
            [
                (header::CONTENT_TYPE, "image/svg+xml".to_string()),
                (header::CACHE_CONTROL, "no-store".to_string()),
            ],
            svg,
        )
            .into_response(),
        None => (StatusCode::PAYLOAD_TOO_LARGE, "too large for a QR code").into_response(),
    }
}

/// The user's i-th Xray link as text (the page's copy button; the link is not in the page itself)
pub(super) async fn sub_xray_link(
    State(app): St,
    Path((code, i)): Path<(String, usize)>,
) -> Response {
    let u = match sub_user(&app, &code) {
        Ok(u) => u,
        Err(r) => return r,
    };
    match crate::xray::panel::user_links(&app, &u).into_iter().nth(i) {
        Some((_, l)) => (
            [
                (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            l,
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

/// QR code of the user's i-th Xray link
pub(super) async fn sub_xray_qr(
    State(app): St,
    Path((code, i)): Path<(String, usize)>,
) -> Response {
    let u = match sub_user(&app, &code) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let Some((_, l)) = crate::xray::panel::user_links(&app, &u).into_iter().nth(i) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    match util::qr_svg(&l) {
        Some(svg) => (
            [
                (header::CONTENT_TYPE, "image/svg+xml".to_string()),
                (header::CACHE_CONTROL, "no-store".to_string()),
            ],
            svg,
        )
            .into_response(),
        None => (StatusCode::PAYLOAD_TOO_LARGE, "too large for a QR code").into_response(),
    }
}

pub(super) async fn sub_json(State(app): St, Path(code): Path<String>, h: HeaderMap) -> Response {
    let u = match sub_user(&app, &code) {
        Ok(u) => u,
        Err(r) => return r,
    };
    crate::devices::note(&app, &u, &h);
    let sealed = crate::devices::wants_seal(&h);
    let mut data = sub_data(&app, &u);
    // 3.77: anything but the Kanki app gets no link with a secret
    if !sealed {
        web_only(&mut data);
    }
    crate::devices::reply(&h, &code, Json(data).into_response()).await
}

/// The user of a base64 subscription for other apps; the app is remembered among the user's devices
pub(super) fn other_app(app: &App, code: &str, h: &HeaderMap) -> Result<User, Response> {
    let u = sub_user(app, code)?;
    crate::devices::note(app, &u, h);
    Ok(u)
}

/// The combined subscription the page offers for v2rayNG / V2Box: one Hysteria2 link per server (through
/// its tunnel when it has one, like the page shows) and every Xray link (base64)
pub(super) async fn sub_v2(State(app): St, Path(code): Path<String>, h: HeaderMap) -> Response {
    let u = match other_app(&app, &code, &h) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let lines = v2_links(&app, &u);
    sub_lines_reply(&app, &u, lines, &h)
}

/// The `subscription-userinfo` header value (V2Box, v2rayNG, Hiddify show the volume and the end date)
pub(crate) fn sub_userinfo(u: &User) -> String {
    let total = (u.limit_gb * 1_073_741_824.0) as i64;
    format!(
        "upload=0; download={}; total={}; expire={}",
        u.used_bytes.max(0),
        total,
        u.expires_at
    )
}

/// The `profile-title` header value: the panel's name and the account's, base64 so any language passes
pub(crate) fn sub_title(app: &App, u: &User) -> String {
    format!(
        "base64:{}",
        util::b64(format!("{} · {}", app.db.get("panel_name").trim(), u.username).as_bytes())
    )
}

/// The name of the status entry: what is left of the volume and of the days, as the app shows it on
/// every refresh ("∞" = no limit / no end date)
pub(crate) fn status_name(u: &User, now_ts: i64) -> String {
    let left = if u.limit_gb > 0.0 {
        format!("{:.2} GB", (u.limit_gb - u.used_gb()).max(0.0))
    } else {
        "∞".to_string()
    };
    let days = if u.expires_at > 0 {
        ((u.expires_at - now_ts).max(0) + 86399) / 86400
    } else {
        -1
    };
    let days = if days < 0 {
        "∞".to_string()
    } else {
        days.to_string()
    };
    let state = if u.active() {
        String::new()
    } else {
        format!("⛔ {} · ", u.status())
    };
    format!("{}📊 {} left · ⏳ {} days", state, left, days)
}

/// The status entry: a VLESS line to this device itself (127.0.0.1, port 1) that carries no traffic, only
/// its name with the live remaining volume and days, so the app shows them at the top of the list
pub(crate) fn status_line(u: &User, now_ts: i64) -> String {
    format!("vless://00000000-0000-0000-0000-000000000000@127.0.0.1:1?type=tcp&security=none&encryption=none#{}", pct(&status_name(u, now_ts)))
}

/// A base64 subscription of `lines` for the app that asks (`formats::lines_reply`)
pub(super) fn sub_lines_reply(app: &App, u: &User, lines: Vec<String>, h: &HeaderMap) -> Response {
    crate::formats::lines_reply(app, u, lines, &util::user_agent(h), false)
}

/// Every Xray link of a user as a full Xray client config (a JSON array, which v2rayNG imports as profiles)
pub(super) async fn sub_xray_json(
    State(app): St,
    Path(code): Path<String>,
    h: HeaderMap,
) -> Response {
    let u = match other_app(&app, &code, &h) {
        Ok(u) => u,
        Err(r) => return r,
    };
    crate::formats::reply(
        &app,
        &u,
        crate::formats::Format::Xray,
        &util::user_agent(&h),
    )
}

/// One subscription answer for an account found without its code in the URL: the same as
/// `/sub/<code>/<kind>`, never cached and never handed on as a referrer
pub(super) async fn sub_kind(
    app: Arc<App>,
    u: User,
    kind: &str,
    q: &HashMap<String, String>,
    h: HeaderMap,
) -> Response {
    let code = u.sub_code();
    let mut r = match kind {
        "" => sub_open(&app, u, q.get("format"), &h).await,
        "raw" => sub_raw(State(app), Path(code), h).await,
        "json" => sub_json(State(app), Path(code), h).await,
        "xray" => sub_xray(State(app), Path(code), h).await,
        "xjson" => sub_xray_json(State(app), Path(code), h).await,
        "v2" => sub_v2(State(app), Path(code), h).await,
        "v2qr" => sub_v2_qr(State(app), Path(code)).await,
        _ => return crate::devices::miss(),
    };
    let hd = r.headers_mut();
    hd.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    hd.insert(
        header::REFERRER_POLICY,
        header::HeaderValue::from_static("no-referrer"),
    );
    r
}

/// Whether a request for the account's one link comes from a V2Ray app (it gets the subscription) and not from a browser
/// (it gets the page). 4.2: a browser asks for a page (`Accept: text/html`); every other program is an app, also one
/// whose name the panel does not know (it got the page's HTML and showed no server). The Kanki app asks its own way.
pub(crate) fn v2_client(h: &HeaderMap) -> bool {
    let of = |k: header::HeaderName| {
        h.get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    let (_, name) = crate::devices::kind_of(&of(header::USER_AGENT));
    let accept = of(header::ACCEPT);
    match name {
        "Kanki Windows" | "Kanki Android" => false,
        "Browser" => !accept.is_empty() && !accept.contains("text/html"),
        _ => true,
    }
}

pub(super) async fn sub_hashed(
    State(app): St,
    Path(hash): Path<String>,
    q: Query<HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    match crate::sublink::user_by_hash(&app, &hash) {
        Some(u) => sub_kind(app, u, "", &q.0, h).await,
        None => crate::devices::miss(),
    }
}

pub(super) async fn sub_hashed_kind(
    State(app): St,
    Path((hash, kind)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    if !crate::sublink::KINDS.contains(&kind.as_str()) {
        return crate::devices::miss();
    }
    match crate::sublink::user_by_hash(&app, &hash) {
        Some(u) => sub_kind(app, u, &kind, &HashMap::new(), h).await,
        None => crate::devices::miss(),
    }
}

/// The code in `X-Kanki-Sub` (or `Authorization: Bearer`): the account it names, or the miss answer
pub(super) fn header_user(app: &App, h: &HeaderMap) -> Result<User, Response> {
    let code = crate::sublink::header_code(h).ok_or_else(crate::devices::miss)?;
    // 3.67.2: an app may send only the digits of the code (what a user typed); the page then names the full code
    if !code.contains('-') {
        return app
            .db
            .user_by_bare_code(&code)
            .ok_or_else(crate::devices::miss);
    }
    sub_user(app, &code)
}

pub(super) async fn sub_header(
    State(app): St,
    q: Query<HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    match header_user(&app, &h) {
        Ok(u) => sub_kind(app, u, "", &q.0, h).await,
        Err(r) => r,
    }
}

pub(super) async fn sub_header_kind(
    State(app): St,
    Path(kind): Path<String>,
    h: HeaderMap,
) -> Response {
    if !crate::sublink::KINDS.contains(&kind.as_str()) {
        return crate::devices::miss();
    }
    match header_user(&app, &h) {
        Ok(u) => sub_kind(app, u, &kind, &HashMap::new(), h).await,
        Err(r) => r,
    }
}

/// Subscription of only the user's Xray links (base64, for v2rayNG / V2Box)
pub(super) async fn sub_xray(State(app): St, Path(code): Path<String>, h: HeaderMap) -> Response {
    let u = match other_app(&app, &code, &h) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let lines: Vec<String> = crate::xray::panel::user_links(&app, &u)
        .into_iter()
        .map(|x| x.1)
        .collect();
    sub_lines_reply(&app, &u, lines, &h)
}

/// Raw subscription for v2rayNG / Hiddify (Hysteria2 + WireGuard URIs, base64)
pub(super) async fn sub_raw(State(app): St, Path(code): Path<String>, h: HeaderMap) -> Response {
    let u = match other_app(&app, &code, &h) {
        Ok(u) => u,
        Err(r) => return r,
    };
    // a V2Ray account: the same links as /v2 (Xray and Hysteria2), never a WireGuard link (3.58.1)
    let lines = if u.tier() == crate::access::Tier::Basic {
        v2_links(&app, &u)
    } else {
        other_app_links(&app, &u)
    };
    sub_lines_reply(&app, &u, lines, &h)
}
