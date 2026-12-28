//! What a server answers its panel, and Hysteria2's question whether a login may pass
use super::*;

pub fn node_router(app: Arc<App>) -> Router {
    // every /agent/ route takes only requests the panel signed with this node's token (3.65)
    let agent = Router::new()
        .route("/agent/info", get(agent_info))
        .route("/agent/sync", post(agent_sync))
        .route("/agent/repair", post(agent_repair))
        .route("/agent/update", post(agent_update))
        .route("/agent/ports", post(agent_ports))
        .route("/agent/awg", post(agent_awg))
        .route("/agent/remove", post(agent_remove))
        .route("/agent/setup-tunnel", post(agent_setup_tunnel))
        .route("/agent/domain", post(crate::domain::agent_domain))
        .route_layer(axum::middleware::from_fn_with_state(
            app.clone(),
            node_signed,
        ))
        // what `node_signed` let through is read whole
        .layer(axum::extract::DefaultBodyLimit::max(NODE_SYNC_MAX));
    Router::new()
        .merge(agent)
        // the Hysteria server of this machine (it cannot sign): loopback and its own key, see `hy2_auth`
        .route("/hy2/auth", post(hy2_auth))
        .layer(axum::extract::DefaultBodyLimit::max(NODE_BODY_MAX))
        .with_state(app)
}

/// The largest request a node reads from anybody, before it knows who sends it
pub(super) const NODE_BODY_MAX: usize = 2 * 1024 * 1024;
/// 4.6.1: … and from the panel, whose signed size comes first (`sign::SIZE`): a sync carries every user of the panel, some
/// 350 bytes each with all cores. Before, some 6000 users were the end: the node refused the sync
pub(crate) const NODE_SYNC_MAX: usize = 32 << 20;

/// How much of this request's body is read: more than `NODE_BODY_MAX` only when the panel signed for that size
fn body_limit(secret: &str, parts: &axum::http::request::Parts, path: &str) -> usize {
    parts
        .headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| (NODE_BODY_MAX..=NODE_SYNC_MAX).contains(n))
        .filter(|n| {
            crate::sign::size_signed(
                secret,
                &parts.headers,
                parts.method.as_str(),
                path,
                *n,
                now(),
            )
        })
        .unwrap_or(NODE_BODY_MAX)
}

/// A request to this node's agent must be signed by the panel with the node token (`sign`): an unsigned
/// one (the bare token of before 3.65 too), an old one, a changed one or one seen before is refused with
/// 401 before any handler runs.
pub(super) async fn node_signed(
    State(app): St,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let want = app
        .env
        .get("NODE_TOKEN")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let (parts, body) = req.into_parts();
    let path = parts
        .uri
        .path_and_query()
        .map(|p| p.as_str())
        .unwrap_or("/")
        .to_string();
    let limit = body_limit(&want, &parts, &path);
    let Ok(bytes) = axum::body::to_bytes(body, limit).await else {
        return err(StatusCode::PAYLOAD_TOO_LARGE, "request too large");
    };
    if let Err(r) = crate::sign::verify(
        &want,
        &parts.headers,
        parts.method.as_str(),
        &path,
        &bytes,
        now(),
    ) {
        return err(StatusCode::UNAUTHORIZED, r.text());
    }
    let nonce = crate::sign::nonce_of(&parts.headers);
    // 3.85.2: a body sealed by the panel (a node reached over plain http) is opened here, after its signature
    // checked out; its answer is then sealed the same way
    let mut parts = parts;
    let sealed = match parts
        .headers
        .get(crate::sign::ENC)
        .map(|v| v.to_str().unwrap_or(""))
    {
        None => false,
        Some(crate::sign::ENC_V1) => true,
        Some(_) => return err(StatusCode::BAD_REQUEST, "unknown body sealing"),
    };
    let bytes = if sealed {
        let Some(n) = nonce.as_deref() else {
            return err(StatusCode::BAD_REQUEST, "a sealed body needs a nonce");
        };
        let Some(plain) = crate::sign::open_body(&want, crate::sign::Way::Request, n, &bytes)
        else {
            return err(StatusCode::BAD_REQUEST, "the sealed body does not open");
        };
        parts.headers.remove(crate::sign::ENC);
        parts.headers.remove(axum::http::header::CONTENT_LENGTH);
        axum::body::Bytes::from(plain)
    } else {
        bytes
    };
    let res = next
        .run(axum::extract::Request::from_parts(
            parts,
            axum::body::Body::from(bytes),
        ))
        .await;
    // 3.69: the answer is signed too (the node's token, bound to the panel's request): a changed SyncResp or one
    // played back from before is refused by the panel
    let Some(nonce) = nonce else { return res };
    let (mut rp, body) = res.into_parts();
    let Ok(body) = axum::body::to_bytes(body, NODE_REPLY_MAX).await else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "answer too large");
    };
    let body = if sealed {
        let Some(b) = crate::sign::seal_body(&want, crate::sign::Way::Reply, &nonce, &body) else {
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the answer could not be sealed",
            );
        };
        rp.headers.remove(axum::http::header::CONTENT_LENGTH);
        if let Ok(v) = axum::http::HeaderValue::from_str(crate::sign::ENC_V1) {
            rp.headers.insert(crate::sign::ENC, v);
        }
        axum::body::Bytes::from(b)
    } else {
        body
    };
    for (k, v) in crate::sign::reply_headers(&want, &nonce, rp.status.as_u16(), &body) {
        if let Ok(v) = axum::http::HeaderValue::from_str(&v) {
            rp.headers.insert(k, v);
        }
    }
    Response::from_parts(rp, axum::body::Body::from(body))
}

/// The largest answer of a node's agent route that is signed (a sync answer is a few KB to a few MB)
pub(crate) const NODE_REPLY_MAX: usize = 64 << 20;

pub(super) async fn hy2_auth(
    State(app): St,
    peer: axum::extract::ConnectInfo<std::net::SocketAddr>,
    uri: axum::http::Uri,
    h: HeaderMap,
    Json(b): Json<Value>,
) -> Response {
    // only the Hysteria server on this machine asks (http://127.0.0.1/…): not through Caddy (it adds an
    // X-Forwarded-For) and not from outside (old node installs listen on every address); otherwise
    // anyone could test subscription codes without a limit
    if !peer.0.ip().is_loopback() || h.contains_key("x-forwarded-for") {
        return Json(json!({ "ok": false })).into_response();
    }
    // and with the key only Hysteria's config on this machine has (3.65): another local program cannot
    // test codes either
    if !hy2_key_ok(
        crate::hy2::auth_key().as_deref(),
        crate::hy2::keyless_allowed(),
        uri.query(),
    ) {
        return Json(json!({ "ok": false })).into_response();
    }
    let who = crate::hy2::allowed_login(
        &app.hy2_allowed.lock().unwrap_or_else(|e| e.into_inner()),
        b["auth"].as_str().unwrap_or(""),
    );
    // Hysteria knows this login by the id it gets here from now on
    let id = match who {
        Some((pass, name)) => crate::hy2meter::login(&app, &name, pass).await,
        None => None,
    };
    match id {
        Some(id) => Json(json!({ "ok": true, "id": id })),
        None => Json(json!({ "ok": false })),
    }
    .into_response()
}

/// The `k` of `/hy2/auth?k=…` against this machine's key. 3.68: no key file = no login (fail closed), except
/// where Kanki knowingly kept an older Hysteria without the key (`keyless`)
pub(crate) fn hy2_key_ok(want: Option<&str>, keyless: bool, query: Option<&str>) -> bool {
    let Some(want) = want else { return keyless };
    let got = query
        .unwrap_or("")
        .split('&')
        .find_map(|kv| kv.strip_prefix("k="))
        .unwrap_or("");
    !got.is_empty() && util::ct_eq(got, want)
}

pub(super) async fn agent_info(State(app): St) -> Response {
    Json(crate::apply::local_info_async(&app).await).into_response()
}

pub(super) async fn agent_sync(State(app): St, Json(req): Json<SyncReq>) -> Response {
    Json(crate::apply::apply_local(&app, req).await).into_response()
}

pub(super) async fn agent_repair(State(_): St) -> Response {
    Json(
        tokio::task::spawn_blocking(crate::admin::repair_services)
            .await
            .unwrap_or_else(|_| json!({"ok": false})),
    )
    .into_response()
}

pub(super) async fn agent_ports(State(_): St, Json(b): Json<Value>) -> Response {
    Json(
        tokio::task::spawn_blocking(move || crate::admin::set_ports(&b))
            .await
            .unwrap_or_else(|_| json!({"ok": false})),
    )
    .into_response()
}

pub(super) async fn agent_awg(State(app): St, Json(b): Json<Value>) -> Response {
    Json(match crate::apply::set_awg(&app, &b).await {
        Ok(()) => json!({ "ok": true }),
        Err(e) => json!({ "ok": false, "error": e }),
    })
    .into_response()
}

/// The panel deleted this node: everything the node runs is removed (just after this answer)
pub(super) async fn agent_remove(State(_): St) -> Response {
    std::thread::spawn(crate::admin::remove_node);
    Json(json!({"ok": true})).into_response()
}

/// The panel asks this node to run the server agent too (tunnels, Xray on the same machine)
pub(super) async fn agent_setup_tunnel(State(_): St, Json(b): Json<Value>) -> Response {
    let (panel, id, token) = (
        b["panel"].as_str().unwrap_or(""),
        b["id"].as_str().unwrap_or(""),
        b["token"].as_str().unwrap_or(""),
    );
    let insecure = b["insecure"].as_bool().unwrap_or(false);
    let r = tokio::task::spawn_blocking({
        let (p, i, t) = (panel.to_string(), id.to_string(), token.to_string());
        move || crate::admin::setup_tunnel_agent(&p, &i, &t, insecure)
    })
    .await
    .unwrap_or(Err("setup crashed".into()));
    match r {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => Json(json!({"ok": false, "error": e})).into_response(),
    }
}

pub(super) async fn agent_update(State(app): St) -> Response {
    match crate::admin::self_update(&app).await {
        // (the tunnel agent of this machine, which runs the same file, was restarted by self_update)
        Ok(v) => Json(json!({"ok": true, "version": v})).into_response(),
        Err(e) => Json(json!({"ok": false, "error": e})).into_response(),
    }
}
