//! One config of one account: its file, its QR code and the AmneziaVPN backup
use super::*;

pub(super) async fn config_file_extra(
    st: St,
    Path((id, proto, extra)): Path<(i64, String, String)>,
    q: Query<HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    let code =
        q.0.get("sub")
            .cloned()
            .filter(|s| !s.is_empty())
            .or_else(|| crate::sublink::header_code(&h))
            .unwrap_or_default();
    let r = build_config(st, id, proto, q.0, &extra, Some(&h)).await;
    crate::devices::reply(&h, &code, r).await
}

pub(super) async fn config_file(
    st: St,
    Path((id, proto)): Path<(i64, String)>,
    q: Query<HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    let code =
        q.0.get("sub")
            .cloned()
            .filter(|s| !s.is_empty())
            .or_else(|| crate::sublink::header_code(&h))
            .unwrap_or_default();
    let r = build_config(st, id, proto, q.0, "", Some(&h)).await;
    crate::devices::reply(&h, &code, r).await
}

pub(super) fn text_conf(s: String) -> Response {
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; charset=utf-8".to_string(),
        )],
        s,
    )
        .into_response()
}

/// For the sales bot: the config of one protocol on one server -> (file name, text).
/// `tunnel`: the copy through the server's tunnel.
pub async fn bot_config(
    app: &Arc<App>,
    u: &User,
    n: &Node,
    proto: &str,
    tunnel: bool,
) -> Option<(String, String)> {
    let mut q: HashMap<String, String> = HashMap::new();
    q.insert("sub".to_string(), u.sub_code().to_string());
    q.insert(
        "node".to_string(),
        if tunnel {
            format!("{}{}", n.id, TUNNEL_SUFFIX)
        } else {
            n.id.clone()
        },
    );
    let resp = build_config(State(app.clone()), u.id, proto.to_string(), q, "", None).await;
    if resp.status() != StatusCode::OK {
        return None;
    }
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20).await.ok()?;
    let text = String::from_utf8(bytes.to_vec()).ok()?;
    Some((conf_file_name_via(app, u, n, proto, tunnel), text))
}

/// Every config of a user that AmneziaVPN can hold, as (name in the app, .conf text or Xray link), for its backup, in the
/// order the owner chose (3.34): AmneziaWG straight to each server, then AmneziaWG through the Iran tunnel, then WireGuard,
/// then the Xray links. 3.77: the names are short and visual: «🇩🇪 AWG» straight, «🇮🇷→🇩🇪 AWG» through Iran (WG, AWG, Xray).
pub async fn amnezia_configs(app: &Arc<App>, u: &User) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    // 3.78: the AmneziaVPN backup (AWG + WG + Xray) is PRO and VIP; a BASIC account has only the V2Ray link; an
    // account that is not active has none
    if u.tier() == crate::access::Tier::Basic || !u.active() {
        return out;
    }
    let nodes = user_nodes(app, u);
    // (protocol, its short name, only the configs through Iran / only the straight ones / both)
    for (proto, title, want) in [
        ("amneziawg", "AWG", Some(false)),
        ("amneziawg", "AWG", Some(true)),
        ("wireguard", "WG", None),
    ] {
        for n in &nodes {
            let cc = crate::exitgeo::cc(app, &n.id);
            for tunnel in [false, true] {
                let has = if tunnel {
                    twin_protos(app, u, n)
                } else {
                    node_protos(app, u, n)
                };
                if !has.contains(&proto) {
                    continue;
                }
                // a server reached only through Iran has no straight config: its own config goes with the tunnelled ones
                let via_iran = tunnel || crate::direct::through_tunnel(app, n);
                if want.is_some_and(|w| w != via_iran) {
                    continue;
                }
                if let Some((_, text)) = bot_config(app, u, n, proto, tunnel).await {
                    out.push((amnezia_name(via_iran, &cc, title), text));
                }
            }
        }
    }
    // then every Xray link the app can read (VLESS with Reality or TLS, VMess, Trojan, Shadowsocks); Hysteria2 it cannot
    for c in xray_confs(app, u) {
        // (an encrypted VLESS needs a newer Xray than the app has)
        let sealed = c.link.starts_with("vless://") && !c.link.contains("encryption=none");
        if sealed || crate::amnezia::server(&c.link, "Xray").is_none() {
            continue;
        }
        out.push((amnezia_name(c.via == Via::Tunnel, &c.cc, "Xray"), c.link));
    }
    unique_names(out)
}

/// «🇩🇪 AWG» / «🇮🇷→🇩🇪 AWG»: the exit's flag (the Iran flag and an arrow first through the tunnel) and WG, AWG or Xray
pub fn amnezia_name(via_iran: bool, cc: &str, proto: &str) -> String {
    let to = crate::amnezia::flag(cc);
    let to = if to.is_empty() {
        "🌐".to_string()
    } else {
        to
    };
    if via_iran {
        format!("{}→{} {}", crate::amnezia::flag("IR"), to, proto)
    } else {
        format!("{} {}", to, proto)
    }
}

/// `h`: the request of an app (its device is remembered); None = the panel's own bots
pub(super) async fn build_config(
    State(app): St,
    id: i64,
    proto: String,
    q: HashMap<String, String>,
    extra: &str,
    h: Option<&HeaderMap>,
) -> Response {
    // the code in the link (`?sub=`), or (app 1.45) in `X-Kanki-Sub` so it is never in a URL; the account must be
    // the one of the path's id either way
    let sub = q
        .get("sub")
        .cloned()
        .filter(|s| !s.is_empty())
        .or_else(|| h.and_then(crate::sublink::header_code))
        .unwrap_or_default();
    let code = parse_code(&sub).map(|x| x.1).unwrap_or(sub);
    let Some(u) = app.db.user_by_code(id, &code) else {
        return crate::devices::miss();
    };
    if let Some(h) = h {
        crate::devices::note(&app, &u, h);
    }
    let node_id = q.get("node").cloned().unwrap_or_else(|| "local".into());
    // the second entry of a server: the same server, the link through the tunnel
    let (node_id, via_tunnel) = match node_id.strip_suffix(TUNNEL_SUFFIX) {
        Some(b) => (b.to_string(), true),
        None => (
            node_id,
            q.get("via").map(|v| v == "tunnel").unwrap_or(false),
        ),
    };
    // an account that is off, run out or over its data gets no config
    if !u.active() {
        return (StatusCode::FORBIDDEN, "account not active").into_response();
    }
    let Some(n) = app.db.node(&node_id).filter(|n| n.enabled) else {
        return (StatusCode::NOT_FOUND, "node").into_response();
    };
    if !app.db.serves(&u, &n, app.db.drain_keep(&n).as_ref()) {
        return (StatusCode::FORBIDDEN, "node not allowed").into_response();
    }
    let qr = |s: &str| -> Response {
        match util::qr_svg(s) {
            Some(svg) => {
                ([(header::CONTENT_TYPE, "image/svg+xml".to_string())], svg).into_response()
            }
            None => (StatusCode::PAYLOAD_TOO_LARGE, "too large for a QR code").into_response(),
        }
    };
    // the copy through the server's tunnel: its Iran address and the port that address carries here
    let core = match proto.as_str() {
        "wireguard" => "wg",
        "amneziawg" => "awg",
        "hysteria2" => "hy2",
        _ => return (StatusCode::NOT_FOUND, "proto").into_response(),
    };
    // a core switched off on this server gives no config
    if crate::cores::is_off(&app, &n.id, core) {
        return (
            StatusCode::NOT_FOUND,
            "protocol switched off on this server",
        )
            .into_response();
    }
    let tw = if via_tunnel {
        match crate::twin::of_node_core(&app, &n, core) {
            Some(t) => Some(t),
            None => return (StatusCode::NOT_FOUND, "this server has no tunnel").into_response(),
        }
    } else {
        None
    };
    if proto == "hysteria2" {
        if !u.has_proto("hy2") {
            return (StatusCode::FORBIDDEN, "protocol not allowed").into_response();
        }
        let entry = format!("{}{}", n.id, if tw.is_some() { TUNNEL_SUFFIX } else { "" });
        let confs = v2_confs(&app, &u);
        let Some(s) = hy2_of(&confs, &entry) else {
            return (StatusCode::NOT_FOUND, "Hysteria2 is not on this server").into_response();
        };
        return if extra == "qr" {
            qr(s)
        } else {
            text_conf(s.to_string())
        };
    }
    let p = core;
    if !u.has_proto(p) {
        return (StatusCode::FORBIDDEN, "protocol not allowed").into_response();
    }
    // WireGuard goes only through a tunnel: straight to a server abroad its handshake does not pass in Iran
    if p == "wg" && tw.is_none() && !crate::direct::through_tunnel(&app, &n) {
        return (
            StatusCode::FORBIDDEN,
            "WireGuard goes only through a tunnel",
        )
            .into_response();
    }
    if p == "wg" && extra == "uri" {
        return match wg_uri(&app, &u, &n, tw.as_ref()) {
            Some(x) => text_conf(x),
            None => (
                StatusCode::NOT_FOUND,
                "protocol not installed on this server",
            )
                .into_response(),
        };
    }
    let s = match crate::formats::WgConf::of(&app, &u, &n, p == "awg", tw.as_ref()) {
        Ok(c) => c.text(),
        Err(e) => return e.into_response(),
    };
    if extra == "qr" {
        return qr(&s);
    }
    if extra == "text" {
        return text_conf(s);
    }
    let fname = conf_file_name_via(&app, &u, &n, &proto, tw.is_some());
    (
        [
            (
                header::CONTENT_TYPE,
                "text/plain; charset=utf-8".to_string(),
            ),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", fname),
            ),
        ],
        s,
    )
        .into_response()
}
