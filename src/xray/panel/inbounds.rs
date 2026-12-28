//! The panel's Xray page: inbounds, and what is shown and tested of them.
use super::*;

/// The largest zip of Xray-core the panel takes from GitHub to hand to its servers
const XRAY_ZIP_MAX: usize = 128 << 20;

/// `base`, or `base-2`, `base-3` … so no two inbounds (other than `id` itself) share a name
pub(super) fn unique_remark(list: &[Inbound], id: &str, base: &str) -> String {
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

pub(super) async fn put_inbound(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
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
    off_thread(move || save_inbound(&app, &b)).await
}

/// Work that waits (Xray is asked, files are written) off the async workers
pub(super) async fn off_thread(f: impl FnOnce() -> Response + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(f).await {
        Ok(r) => r,
        Err(e) => {
            eprintln!("xray: a request failed: {}", e);
            err(StatusCode::INTERNAL_SERVER_ERROR, "the request failed")
        }
    }
}

/// A user of no account, for trying an inbound out
fn nobody() -> User {
    User {
        code: "0".repeat(20),
        enabled: true,
        protocols: "xray".into(),
        ..Default::default()
    }
}

/// Checks an inbound as the form sent it, tries it out and saves it. Blocking.
fn save_inbound(app: &App, b: &Value) -> Response {
    let (_cfg, mut s) = edit(app);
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
        if ib.more.pass.is_empty() || ib.more.pass == "set" {
            ib.more.pass = o.more.pass.clone();
        }
    } else {
        ib.enc_private.clear();
        ib.enc_public.clear();
    }
    // 3.85: the id as it was looked up (trimmed), or a new one
    ib.id = id;
    if ib.id.is_empty() || old.is_none() {
        ib.id = rand_token(6).to_lowercase();
    }
    let own = ["tunnel", "mixed"].contains(&ib.protocol.as_str());
    if !own && !USER_PROTOCOLS.contains(&ib.protocol.as_str()) {
        return err(
            StatusCode::BAD_REQUEST,
            "protocol: vless, vmess, trojan, shadowsocks, tunnel or mixed",
        );
    }
    if own {
        ib.network = "tcp".into();
        ib.header.clear();
        if ib.protocol == "mixed" || ib.security == "reality" {
            ib.security = "none".into();
        }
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
    let role = crate::access::server_role(app, &ib.server);
    if !role.allows("xray") {
        return err(StatusCode::CONFLICT, &role.refusal("xray"));
    }
    if let Err(e) = check_cdn_address(&s, &mut ib) {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    let mut more = ib.more.clone();
    if let Err(e) = more
        .check(&ib)
        .and_then(|()| more.keys(old.as_ref().map(|o| &o.more)))
    {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    ib.more = more;
    if ib.port == crate::xray::API_PORT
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
    let holds = crate::ports::book(app);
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
                    crate::agents::port_busy(app, &ib.server, ib.port, u, &["kanki-xray.service"])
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
    // Xray itself says whether it takes this inbound, before anything is saved: a server that is given one it does not
    // take keeps its old config, without the accounts made since
    let checked = match crate::xray::tool::check_inbound(&inbound_json(&ib, &[nobody()])) {
        Ok(c) => c,
        Err(e) => {
            return err(
                StatusCode::BAD_REQUEST,
                &format!("Xray does not take it: {}", e),
            )
        }
    };
    match s.inbounds.iter_mut().find(|o| o.id == ib.id) {
        Some(o) => *o = ib.clone(),
        None => s.inbounds.push(ib.clone()),
    }
    save(app, &s);
    Json(json!({ "ok": true, "id": ib.id, "checked": checked, "refused": refused_by_apps(&ib) }))
        .into_response()
}

pub(super) async fn del_inbound(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    let (cfg, mut s) = edit(&app);
    keep_inbounds(&mut s, |x| x.id != id);
    save(&app, &s);
    drop(cfg);
    // its traffic counter and what the log said of it
    crate::cleanup::tidy(&app);
    Json(json!({ "ok": true })).into_response()
}

pub(super) async fn reset_inbound(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    guard!(app, h, "nodes");
    let _one = ibt_lock();
    let mut t = ib_traffic(&app);
    t.remove(&id);
    app.db
        .set("xray_ibt", &serde_json::to_string(&t).unwrap_or_default());
    Json(json!({ "ok": true })).into_response()
}

/// A copy of an inbound on the next free port, switched off until the admin checks it.
pub(super) async fn clone_inbound(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    guard!(app, h, "nodes");
    let (_cfg, mut s) = edit(&app);
    let Some(mut ib) = s.inbounds.iter().find(|x| x.id == id).cloned() else {
        return err(StatusCode::NOT_FOUND, "no such inbound");
    };
    let taken = [crate::xray::API_PORT];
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
pub(super) async fn inbound_clients(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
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
                "cdn_link": link_cdn(&s, ib, u).unwrap_or_default(),
            })
        })
        .collect();
    Json(json!({ "clients": list })).into_response()
}

pub(super) async fn inbound_preview(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    guard!(app, h, "nodes");
    let s = settings(&app);
    let Some(ib) = s.inbounds.iter().find(|x| x.id == id) else {
        return err(StatusCode::NOT_FOUND, "no such inbound");
    };
    let users = match users_on(&app, &ib.server) {
        Ok(l) => l,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    };
    let mut v = inbound_json(ib, &users);
    mask_private(&mut v);
    Json(v).into_response()
}

/// 3.69: a preview never carries a private key (REALITY `privateKey`, an inline TLS `key`, a WireGuard
/// `secretKey`): the server gets them through its signed sync, the admin's browser does not need them
pub(super) const MASK: &str = "••••";

pub(crate) fn mask_private(v: &mut Value) {
    match v {
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                let filled = x.as_str().is_some_and(|s| !s.is_empty())
                    || x.as_array().is_some_and(|a| !a.is_empty());
                let secret = (matches!(
                    k.as_str(),
                    "privateKey"
                        | "secretKey"
                        | "preSharedKey"
                        | "key"
                        | "echServerKeys"
                        | "mldsa65Seed"
                        | "pass"
                ) && filled)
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
pub(super) fn unmask(new: &mut Value, old: &Value) {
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
pub(super) fn masked_text(t: &str) -> String {
    match serde_json::from_str::<Value>(t) {
        Ok(mut v) => {
            mask_private(&mut v);
            v.to_string()
        }
        Err(_) => t.to_string(),
    }
}

/// A JSON text sent back with masks, with the saved secrets put back
pub(super) fn unmasked_text(new: &str, old: &str) -> String {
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
pub(super) fn masked_out(o: &XOut) -> XOut {
    let mut x = o.clone();
    if !x.pass.is_empty() {
        x.pass = MASK.into();
    }
    x.json = masked_text(&x.json);
    for k in [&mut x.more.wg_secret, &mut x.more.wg_psk] {
        if !k.is_empty() {
            *k = MASK.into();
        }
    }
    x.more.warp.clear();
    x
}

/// An outbound from the admin's form, with the secrets of the saved one of that tag put back
pub(super) fn unmasked_out(mut o: XOut, saved: &[XOut]) -> XOut {
    if let Some(old) = saved.iter().find(|x| x.tag == o.tag) {
        if o.pass == MASK {
            o.pass = old.pass.clone();
        }
        o.json = unmasked_text(&o.json, &old.json);
        if o.more.wg_secret == MASK {
            o.more.wg_secret = old.more.wg_secret.clone();
        }
        if o.more.wg_psk == MASK {
            o.more.wg_psk = old.more.wg_psk.clone();
        }
        // the page never sees the accounts of WARP
        o.more.warp = old.more.warp.clone();
    } else {
        o.more.warp.clear();
    }
    o
}

/// The share link and the full client config of one inbound for one user (the admin's preview: the
/// inbound may be stopped; the user must have Xray)
pub(super) async fn inbound_client_config(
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

/// What the page asks about an outbound that is not saved yet
#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct Ask {
    #[serde(flatten)]
    out: XOut,
    /// open a page through it, for real
    #[serde(rename = "try")]
    really: bool,
    /// the other outbounds of the page (it may go out through one of them)
    outs: Vec<XOut>,
}

/// Builds one outbound without saving it (the form shows what Xray will get), and tries it when asked to: a page is
/// opened through it from the panel's server
pub(super) async fn check_out(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "nodes");
    let ask: Ask = match serde_json::from_value(b) {
        Ok(x) => x,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e.to_string()),
    };
    let s = settings(&app);
    let mut o = unmasked_out(ask.out, &s.outs);
    if o.kind == "warp" {
        // an account of its own: two sides with one key take each other's connection away
        o.more.warp = match warp_account(&app).await {
            Ok(w) => [("".to_string(), w)].into(),
            Err(e) => return err(StatusCode::BAD_GATEWAY, &format!("WARP: {}", e)),
        };
    }
    let v = match out_json(&o, s.ipv4, "") {
        Ok(v) => v,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    if !ask.really {
        let mut v = v;
        mask_private(&mut v);
        return Json(v).into_response();
    }
    let mut chain = vec![v];
    let mut via = o.more.via.clone();
    let others: Vec<XOut> = ask
        .outs
        .into_iter()
        .map(|x| unmasked_out(x, &s.outs))
        .collect();
    while let Some(x) = others.iter().find(|x| !via.is_empty() && x.tag == via) {
        let sid = x.more.warp.keys().next().cloned().unwrap_or_default();
        match out_json(x, s.ipv4, &sid) {
            Ok(v) if chain.len() <= others.len() => chain.push(v),
            Ok(_) => {
                return err(
                    StatusCode::BAD_REQUEST,
                    "it goes through itself in a circle",
                )
            }
            Err(e) => return err(StatusCode::BAD_REQUEST, &e),
        }
        via = x.more.via.clone();
    }
    if chain.iter().all(|x| x["tag"] != "direct") {
        chain.push(json!({ "protocol": "freedom", "tag": "direct" }));
    }
    off_thread(
        move || match crate::xray::tool::try_out(&chain, PROBE_URL) {
            Ok(ms) => Json(json!({ "ok": true, "ms": ms })).into_response(),
            Err(e) => Json(json!({ "ok": false, "error": e })).into_response(),
        },
    )
    .await
}

pub(super) async fn new_keys(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    let (p, q) = reality_keys();
    // short ids of every length Xray takes (2 to 16 hex digits), and a client UUID
    let short_ids: Vec<String> = [1usize, 2, 4, 8]
        .iter()
        .map(|n| hex::encode((0..*n).map(|_| rand::random::<u8>()).collect::<Vec<u8>>()))
        .collect();
    Json(json!({ "private": p, "public": q, "short_id": short_ids[3], "short_ids": short_ids, "uuid": user_uuid(&rand_token(24)) })).into_response()
}

pub(super) async fn preview(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    // what the server really gets (no stopped inbounds, certificates filled in)
    let s = runnable(&app);
    let users = match users_on(&app, &id) {
        Ok(l) => l,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    };
    let mut v = build_config(&s, &id, &users);
    mask_private(&mut v);
    Json(v).into_response()
}

pub const XRAYBIN_PATH: &str = "/tunnel/xraybin";

/// An agent that cannot reach GitHub gets the Xray-core release zip through the panel. 3.69: a signed request (or
/// the body token until that server signed one), and only the pinned release (`release::XRAY_VERSION`), checked
/// against its SHA-256 before it is kept or handed out.
pub(super) async fn agent_xraybin(
    State(app): St,
    h: HeaderMap,
    raw: axum::body::Bytes,
) -> Response {
    let Ok(b) = serde_json::from_slice::<Value>(&raw) else {
        return err(StatusCode::BAD_REQUEST, "send JSON");
    };
    let s = match crate::agents::agent_dl_auth(&app, &h, XRAYBIN_PATH, &raw, &b) {
        Ok(s) => s,
        Err(r) => return r,
    };
    // 4.3: a list of sites or countries the server could not fetch itself
    if let Some(url) = b["list"].as_str() {
        let Some((geo, file)) = geo_file(url) else {
            return err(StatusCode::BAD_REQUEST, "unknown file");
        };
        return off_thread(move || {
            let read = crate::xray::tool::lists_of(geo).and_then(|dir| {
                let at = format!("{}/{}", dir.unwrap_or_default(), file);
                std::fs::read(&at).map_err(|e| format!("{}: {}", at, e))
            });
            match read {
                Ok(bytes) => bytes.into_response(),
                Err(e) => err(StatusCode::BAD_GATEWAY, &e),
            }
        })
        .await;
    }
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
                    let url = crate::xray::release_url(crate::release::XRAY_VERSION, zip);
                    let got = match http.get(url).send().await {
                        Ok(r) if r.status().is_success() => {
                            crate::util::body_capped(r, XRAY_ZIP_MAX).await
                        }
                        Ok(r) => Err(format!("GitHub answered {}", r.status())),
                        Err(e) => Err(e.to_string()),
                    };
                    let got = got
                        .inspect_err(|e| eprintln!("xray: {} for a server: {}", zip, e))
                        .ok();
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
                    got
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
