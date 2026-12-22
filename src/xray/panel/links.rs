//! The share links of a user: straight to the server, through its tunnel, through its CDN.
use super::*;

pub(super) fn server_address(app: &App, s: &XraySettings, sid: &str) -> String {
    if let Some(x) = s.servers.iter().find(|x| x.server == sid) {
        if !x.address.trim().is_empty() {
            return x.address.trim().to_string();
        }
    }
    if sid == "local" {
        return crate::api::panel_endpoint(app);
    }
    crate::agents::seen_ip(sid).unwrap_or_default()
}

/// The share link of one inbound for one user.
pub fn link(app: &App, s: &XraySettings, ib: &Inbound, u: &User) -> Option<String> {
    if let Some(x) = cdn_view(s, ib) {
        return link_with(s, &x, u, "");
    }
    link_with(s, ib, u, &server_address(app, s, &ib.server))
}

/// The domain the CDN serves for this inbound: `cdn_address` itself when it is a domain, else (a clean
/// CDN IP) the inbound's Host, else its server's CDN domain ("" = none)
pub(super) fn cdn_front(s: &XraySettings, ib: &Inbound) -> String {
    let a = ib.cdn_address.trim().trim_matches('.').to_ascii_lowercase();
    if is_domain(&a) {
        return a;
    }
    let h = ib.host.trim().trim_matches('.').to_ascii_lowercase();
    if is_domain(&h) {
        return h;
    }
    server_cdn(s, &ib.server)
}

/// The inbound as its links see it when it has a `cdn_address`: dialled at that address, with the CDN's
/// domain as Host and SNI (None = no CDN address)
pub(super) fn cdn_view(s: &XraySettings, ib: &Inbound) -> Option<Inbound> {
    let addr = ib.cdn_address.trim().trim_matches('.');
    if addr.is_empty() {
        return None;
    }
    let front = cdn_front(s, ib);
    let mut x = ib.clone();
    x.link_host = addr.to_string();
    if ib.network != "grpc" && x.host.trim().is_empty() {
        x.host = front.clone();
    }
    // gRPC names the site in its :authority: through the CDN it is the CDN domain, like Host for the others
    if ib.network == "grpc" && x.authority.trim().is_empty() {
        x.authority = front.clone();
    }
    let tls = ib.security == "tls" || ib.link_tls;
    // 3.85: the CDN only has a certificate for its own domain: the SNI is always that one (a typed SNI of the
    // origin made the CDN refuse the handshake)
    if tls && !front.is_empty() {
        x.link_sni = front;
    }
    if tls && ["ws", "httpupgrade"].contains(&ib.network.as_str()) {
        // the CDN speaks WebSocket only over HTTP/1.1
        x.alpn = "http/1.1".into();
    }
    Some(x)
}

/// The browsers a REALITY client may look like. Xray's REALITY lets in only a greeting with an X25519MLKEM768 key, and
/// the others (iOS 14, Android 11, Edge 85 …) send none: with one of them nobody gets in, so their links say Chrome.
const REALITY_FPS: [&str; 3] = ["chrome", "firefox", "safari"];

/// The fingerprints, XHTTP modes and flows Xray takes, and the short ids of REALITY (2 to 16 hex digits, even)
pub(super) fn check_link_values(ib: &Inbound) -> Result<(), String> {
    const FPS: [&str; 11] = [
        "",
        "chrome",
        "firefox",
        "safari",
        "ios",
        "android",
        "edge",
        "360",
        "qq",
        "random",
        "randomized",
    ];
    if !FPS.contains(&ib.fp.as_str()) {
        return Err("fingerprint: chrome, firefox, safari, ios, android, edge, 360, qq, random or randomized".into());
    }
    if ib.network == "xhttp"
        && !["", "auto", "packet-up", "stream-up", "stream-one"].contains(&ib.mode.as_str())
    {
        return Err("XHTTP mode: auto, packet-up, stream-up or stream-one".into());
    }
    if !["", "xtls-rprx-vision"].contains(&ib.flow.as_str()) {
        return Err("flow: empty or xtls-rprx-vision".into());
    }
    let sid_ok = |x: &str| {
        x.len() <= 16 && x.len().is_multiple_of(2) && x.bytes().all(|c| c.is_ascii_hexdigit())
    };
    if !list(&ib.short_ids).iter().all(|x| sid_ok(x)) {
        return Err(
            "REALITY short ids are 2 to 16 hex digits (an even number), comma-separated".into(),
        );
    }
    Ok(())
}

/// The sockets an inbound listens on: (TCP, UDP)
pub(crate) fn ib_sockets(ib: &Inbound) -> (bool, bool) {
    if ib.protocol == "tunnel" {
        let has = |n: &str| ib.more.nets.is_empty() || ib.more.nets.contains(n);
        return (has("tcp"), has("udp"));
    }
    match (ib.protocol.as_str(), ib.network.as_str()) {
        (_, "kcp") => (false, true),
        ("shadowsocks" | "mixed", _) => (true, true),
        _ => (true, false),
    }
}

/// gRPC's mode in a link: "multi" when the inbound asks for it
pub(super) fn grpc_mode(ib: &Inbound) -> &'static str {
    if ib.multi_mode {
        "multi"
    } else {
        "gun"
    }
}

/// Does Xray take the user's address from the CDN's header on this inbound (a CDN-only one that can go through
/// a CDN)?
pub(super) fn cdn_trusted(ib: &Inbound) -> bool {
    ib.cdn_only
        && !ib.cdn_address.trim().is_empty()
        && ["ws", "httpupgrade", "xhttp", "grpc"].contains(&ib.network.as_str())
}

/// Checks (and tidies) an inbound's `cdn_address`: a domain or an IP, an inbound that can go through a
/// CDN, a CDN domain to send when it is an IP, and not together with a typed link address
pub(super) fn check_cdn_address(s: &XraySettings, ib: &mut Inbound) -> Result<(), String> {
    let a = ib.cdn_address.trim().trim_matches('.').to_ascii_lowercase();
    ib.cdn_address = a.clone();
    if ib.cdn_only && a.is_empty() {
        return Err("«only through the CDN» needs a CDN address (without one the links go straight to the server)".into());
    }
    if a.is_empty() {
        return Ok(());
    }
    if a.len() > 253 || (!is_domain(&a) && a.parse::<std::net::IpAddr>().is_err()) {
        return Err(
            "the CDN address is a domain (like cdn.example.com) or an IP of the CDN".into(),
        );
    }
    if !ib.link_host.trim().is_empty() {
        return Err("use either the CDN address or the link address, not both".into());
    }
    let front = cdn_front(s, ib);
    if front.is_empty() {
        return Err(
            "a CDN IP needs the CDN's domain: write it in Host, or give the server its CDN domain"
                .into(),
        );
    }
    let why = cdn_unfit(ib, &front);
    if !why.is_empty() {
        return Err(why.into());
    }
    Ok(())
}

pub(super) fn link_with(
    _s: &XraySettings,
    ib: &Inbound,
    u: &User,
    server_addr: &str,
) -> Option<String> {
    if !USER_PROTOCOLS.contains(&ib.protocol.as_str()) {
        return None;
    }
    let host = if !ib.link_host.trim().is_empty() {
        ib.link_host.trim().to_string()
    } else if ib.acme && ib.security == "tls" && !ib.sni.trim().is_empty() {
        ib.sni.trim().to_string()
    } else {
        server_addr.to_string()
    };
    if host.is_empty() {
        return None;
    }
    let port = if ib.link_port > 0 {
        ib.link_port
    } else {
        ib.port
    };
    let name = if ib.plain_name {
        ib.remark.clone()
    } else if ib.remark.is_empty() {
        format!("{}-{}", ib.protocol, u.username)
    } else {
        format!("{}-{}", ib.remark, u.username)
    };
    let sec = if ib.link_tls {
        "tls"
    } else if ib.security.is_empty() {
        "none"
    } else {
        ib.security.as_str()
    };
    let sni = if !ib.link_sni.is_empty() {
        ib.link_sni.clone()
    } else if ib.security == "reality" {
        list(&ib.names).into_iter().next().unwrap_or_default()
    } else {
        ib.sni.clone()
    };
    let fp = match ib.fp.as_str() {
        "" => "chrome",
        f if ib.security == "reality" && !REALITY_FPS.contains(&f) => "chrome",
        f => f,
    }
    .to_string();
    let path = if ib.path.is_empty() {
        "/".to_string()
    } else {
        ib.path.clone()
    };
    let net = if ib.network.is_empty() {
        "tcp"
    } else {
        ib.network.as_str()
    };
    if ib.protocol == "vmess" {
        let mut v = json!({
            "v": "2", "ps": name, "add": host, "port": port.to_string(), "id": crate::creds::xray_uuid(u), "aid": "0", "scy": "auto",
            "net": net, "type": if ib.header == "http" { "http" } else { "none" }, "host": ib.host, "path": if net == "grpc" { ib.service.clone() } else { path.clone() },
            "tls": if sec == "tls" { "tls" } else { "" }, "sni": sni, "fp": if sec == "tls" { fp.as_str() } else { "" },
        });
        if net == "xhttp" {
            v["mode"] = json!(if ib.mode.is_empty() {
                "auto"
            } else {
                ib.mode.as_str()
            });
        }
        // 3.85: gRPC's mode and authority, and TLS's ALPN, as in the other links (VMess links had none)
        if net == "grpc" {
            v["type"] = json!(grpc_mode(ib));
            v["host"] = json!(ib.authority.trim());
        }
        if sec == "tls"
            && !ib.alpn.is_empty()
            && (!ib.link_tls || !ib.cdn_address.trim().is_empty())
        {
            v["alpn"] = json!(list(&ib.alpn).join(","));
        }
        for (k, x) in into_link(ib, sec) {
            v[k] = json!(x);
        }
        return Some(format!("vmess://{}", b64_std(v.to_string().as_bytes())));
    }
    if ib.protocol == "shadowsocks" {
        let pass = if is_2022(&ib.ss_method) {
            format!("{}:{}", ib.ss_key, ss_user_key(u, &ib.ss_method))
        } else {
            crate::creds::xray_pass(u)
        };
        let ui = b64_url(format!("{}:{}", ib.ss_method, pass).as_bytes());
        return Some(format!(
            "ss://{}@{}#{}",
            ui,
            crate::util::host_port(&host, port),
            pct(&name)
        ));
    }
    let mut q: Vec<String> = vec![format!("type={}", net), format!("security={}", sec)];
    match net {
        "ws" | "httpupgrade" => {
            q.push(format!("path={}", pct(&path)));
            if !ib.host.is_empty() {
                q.push(format!("host={}", pct(&ib.host)));
            }
        }
        "xhttp" => {
            q.push(format!("path={}", pct(&path)));
            if !ib.host.is_empty() {
                q.push(format!("host={}", pct(&ib.host)));
            }
            q.push(format!(
                "mode={}",
                pct(if ib.mode.is_empty() {
                    "auto"
                } else {
                    ib.mode.as_str()
                })
            ));
        }
        "grpc" => {
            q.push(format!("serviceName={}", pct(&ib.service)));
            q.push(format!("mode={}", grpc_mode(ib)));
            if !ib.authority.trim().is_empty() {
                q.push(format!("authority={}", pct(ib.authority.trim())));
            }
        }
        _ => {
            if ib.header == "http" {
                q.push("headerType=http".into());
                q.push(format!("path={}", pct(&path)));
                if !ib.host.is_empty() {
                    q.push(format!("host={}", pct(&ib.host)));
                }
            }
        }
    }
    if sec == "tls" || sec == "reality" {
        if !sni.is_empty() {
            q.push(format!("sni={}", pct(&sni)));
        }
        q.push(format!("fp={}", pct(&fp)));
    }
    // a link-only TLS (a CDN or relay in front) gives no ALPN of the inbound's own, except the CDN's
    let alpn_ok = !ib.link_tls || !ib.cdn_address.trim().is_empty();
    if sec == "tls" && !ib.alpn.is_empty() && alpn_ok {
        q.push(format!("alpn={}", pct(&list(&ib.alpn).join(","))));
    }
    if sec == "tls" && ib.fragment {
        q.push(format!(
            "fragment={},{},{}",
            FRAGMENT.0, FRAGMENT.1, FRAGMENT.2
        ));
    }
    if sec == "reality" {
        q.push(format!("pbk={}", pct(&ib.public)));
        if let Some(sid) = list(&ib.short_ids).into_iter().next() {
            q.push(format!("sid={}", pct(&sid)));
        }
        q.push(format!(
            "spx={}",
            pct(if ib.spx.is_empty() {
                "/"
            } else {
                ib.spx.as_str()
            })
        ));
    }
    q.extend(
        into_link(ib, sec)
            .iter()
            .map(|(k, x)| format!("{}={}", k, pct(x))),
    );
    let cred = if ib.protocol == "trojan" {
        crate::creds::xray_pass(u)
    } else {
        if !ib.flow.is_empty() && net == "tcp" && ib.security != "none" {
            q.push(format!("flow={}", pct(&ib.flow)));
        }
        q.push(format!("encryption={}", pct(&vless_enc(ib).1)));
        crate::creds::xray_uuid(u)
    };
    Some(format!(
        "{}://{}@{}?{}#{}",
        ib.protocol,
        cred,
        crate::util::host_port(&host, port),
        q.join("&"),
        pct(&name)
    ))
}

/// Every Xray link of a user (empty when the user has no Xray).
pub fn user_links(app: &App, u: &User) -> Vec<(String, String)> {
    user_links_at(app, u)
        .into_iter()
        .map(|(n, l, _)| (n, l))
        .collect()
}

/// (name, link, server id) of each Xray share link of a user; each link of a server that has a tunnel
/// (Servers page) is followed by its copy through the tunnel's Iran address
pub(super) fn user_links_at(app: &App, u: &User) -> Vec<(String, String, String)> {
    links_meta(app, u)
        .into_iter()
        .map(|x| (x.name, x.link, x.server))
        .collect()
}

/// (link, exit country code, via) of each Xray share link of a user: via "direct", "cdn" or "tunnel" (the copy
/// through the Iran address), for names that show the route («🇮🇷→🇩🇪 Xray»)
pub fn user_links_geo(app: &App, u: &User) -> Vec<(String, String, &'static str)> {
    links_meta(app, u)
        .into_iter()
        .map(|x| {
            let cc = crate::exitgeo::fields(app, &crate::exitgeo::xray_key(&x.server))["exit_cc"]
                .as_str()
                .unwrap_or("")
                .to_string();
            (x.link, cc, x.via)
        })
        .collect()
}

/// One link of a user with what the app needs to place it: `via` ("direct" = the server's own
/// address, "tunnel" = the copy through the Iran address) and `group` (the same for an inbound's
/// direct link and its tunnel copy, so the app shows them side by side on one row).
pub struct LinkMeta {
    pub name: String,
    pub link: String,
    pub server: String,
    pub via: &'static str,
    pub group: String,
}

pub(super) fn links_meta(app: &App, u: &User) -> Vec<LinkMeta> {
    let s = runnable(app);
    if !s.on || !u.has_proto("xray") || !u.active() {
        return vec![];
    }
    let mut out = vec![];
    let nodes: HashMap<&str, Option<crate::db::Node>> = s
        .servers
        .iter()
        .map(|x| (x.server.as_str(), node_beside(app, &x.server)))
        .collect();
    let mine: Vec<&Inbound> = s
        .inbounds
        .iter()
        .filter(|ib| {
            ib.enabled
                && nodes
                    .get(ib.server.as_str())
                    .is_some_and(|n| on_server(n.as_ref(), u))
                && USER_PROTOCOLS.contains(&ib.protocol.as_str())
                && (ib.only.is_empty() || ib.only.contains(&u.id))
                && s.servers.iter().any(|x| x.server == ib.server)
        })
        .collect();
    let names = pretty_names(app, &s, &mine);
    for ib in mine {
        let name = names
            .get(&ib.id)
            .cloned()
            .unwrap_or_else(|| ib.remark.clone());
        let named = Inbound {
            remark: name.clone(),
            plain_name: true,
            ..ib.clone()
        };
        let Some(l) = link(app, &s, &named, u) else {
            continue;
        };
        let group = format!("{}:{}", ib.server, ib.id);
        let via = if ib.cdn_address.trim().is_empty() {
            "direct"
        } else {
            "cdn"
        };
        out.push(LinkMeta {
            name: name.clone(),
            link: l,
            server: ib.server.clone(),
            via,
            group: group.clone(),
        });
        if let Some(t) = link_tunnel(app, &s, &named, u) {
            out.push(LinkMeta {
                name: t.0,
                link: t.1,
                server: ib.server.clone(),
                via: "tunnel",
                group: group.clone(),
            });
        }
        if let Some(c) = link_cdn(&s, &named, u) {
            out.push(LinkMeta {
                name: c.0,
                link: c.1,
                server: ib.server.clone(),
                via: "cdn",
                group: group.clone(),
            });
        }
        // the other addresses the admin gave this inbound
        for x in ib.more.ext.iter().map(|e| e.view(&named)) {
            if let Some(l) = link_with(&s, &x, u, "") {
                out.push(LinkMeta {
                    name: x.remark,
                    link: l,
                    server: ib.server.clone(),
                    via,
                    group: group.clone(),
                });
            }
        }
    }
    out
}

/// English name of a country code ("" when it is not in the list)
pub(super) fn country(cc: &str) -> &'static str {
    const C: &[(&str, &str)] = &[
        ("DE", "Germany"),
        ("SE", "Sweden"),
        ("GB", "England"),
        ("NL", "Netherlands"),
        ("FI", "Finland"),
        ("FR", "France"),
        ("TR", "Turkey"),
        ("US", "USA"),
        ("CA", "Canada"),
        ("AE", "UAE"),
        ("AM", "Armenia"),
        ("GE", "Georgia"),
        ("AZ", "Azerbaijan"),
        ("RU", "Russia"),
        ("PL", "Poland"),
        ("AT", "Austria"),
        ("CH", "Switzerland"),
        ("IT", "Italy"),
        ("ES", "Spain"),
        ("PT", "Portugal"),
        ("NO", "Norway"),
        ("DK", "Denmark"),
        ("BE", "Belgium"),
        ("IE", "Ireland"),
        ("CZ", "Czechia"),
        ("RO", "Romania"),
        ("BG", "Bulgaria"),
        ("HU", "Hungary"),
        ("GR", "Greece"),
        ("CY", "Cyprus"),
        ("LT", "Lithuania"),
        ("LV", "Latvia"),
        ("EE", "Estonia"),
        ("UA", "Ukraine"),
        ("MD", "Moldova"),
        ("RS", "Serbia"),
        ("KZ", "Kazakhstan"),
        ("QA", "Qatar"),
        ("SA", "Saudi Arabia"),
        ("BH", "Bahrain"),
        ("OM", "Oman"),
        ("IQ", "Iraq"),
        ("IN", "India"),
        ("SG", "Singapore"),
        ("JP", "Japan"),
        ("HK", "Hong Kong"),
        ("KR", "Korea"),
        ("AU", "Australia"),
        ("IR", "Iran"),
        ("LU", "Luxembourg"),
        ("IS", "Iceland"),
        ("SK", "Slovakia"),
        ("SI", "Slovenia"),
        ("HR", "Croatia"),
        ("AL", "Albania"),
        ("MK", "North Macedonia"),
    ];
    let c = cc.trim().to_ascii_uppercase();
    C.iter().find(|x| x.0 == c).map(|x| x.1).unwrap_or("")
}

/// The name of each link in the apps, short: the flag and the country of where it leaves to the internet
/// and the protocol («🇩🇪 Germany · Trojan»); two of one kind on one server get the transport («VLESS XHTTP»),
/// and the port when that is not enough. Its tunnel copy is the same with the Iran flag first (`link_tunnel`).
pub(super) fn pretty_names(
    app: &App,
    _s: &XraySettings,
    list: &[&Inbound],
) -> HashMap<String, String> {
    let proto = |ib: &Inbound| -> String {
        match ib.protocol.as_str() {
            "vless" => "VLESS",
            "vmess" => "VMess",
            "trojan" => "Trojan",
            "shadowsocks" => "SS",
            p => return p.to_uppercase(),
        }
        .to_string()
    };
    let net = |ib: &Inbound| match ib.network.as_str() {
        "grpc" => "gRPC",
        "xhttp" => "XHTTP",
        "ws" => "WS",
        "httpupgrade" => "HTTPUpgrade",
        "kcp" => "mKCP",
        _ => "TCP",
    };
    let mut out = HashMap::new();
    for ib in list {
        let geo = crate::exitgeo::fields(app, &crate::exitgeo::xray_key(&ib.server));
        let cc = geo["exit_cc"].as_str().unwrap_or("").to_string();
        let place = match country(&cc) {
            "" => crate::agents::server_names(app)
                .get(&ib.server)
                .cloned()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| {
                    if ib.server == "local" {
                        "Main".into()
                    } else {
                        ib.server.clone()
                    }
                }),
            c => c.to_string(),
        };
        let flag = crate::amnezia::flag(&cc);
        let same: Vec<&&Inbound> = list
            .iter()
            .filter(|x| x.server == ib.server && proto(x) == proto(ib))
            .collect();
        let kind = if same.len() < 2 {
            proto(ib)
        } else if same.iter().filter(|x| net(x) == net(ib)).count() < 2 {
            format!("{} {}", proto(ib), net(ib))
        } else {
            format!("{} {} {}", proto(ib), net(ib), ib.port)
        };
        let name = if flag.is_empty() {
            format!("{} · {}", place, kind)
        } else {
            format!("{} {} · {}", flag, place, kind)
        };
        out.insert(ib.id.clone(), name);
    }
    out
}

/// (name, link) of an inbound's copy through its server's tunnel: the Iran address and the port it carries
/// to this inbound; TLS keeps the server's own name. None = the server has no tunnel, or the link already
/// goes through another address (a CDN or a typed link address).
pub(super) fn link_tunnel(
    app: &App,
    s: &XraySettings,
    ib: &Inbound,
    u: &User,
) -> Option<(String, String)> {
    if !ib.link_host.trim().is_empty() || ib.link_port > 0 || !ib.cdn_address.trim().is_empty() {
        return None;
    }
    let tw = crate::twin::of_server(app, &ib.server, ib.port, ib.network != "kcp")?;
    let own = server_address(app, s, &ib.server);
    let mut x = ib.clone();
    x.link_host = tw.host.clone();
    // only when a tunnel really brings this inbound's port to the server (else the copy never connects)
    x.link_port = tw.carried(app, ib.port, ib.network != "kcp")?;
    let tls = ib.security == "tls" || ib.link_tls;
    let own_name = if ib.acme && !ib.sni.trim().is_empty() {
        ib.sni.trim().to_string()
    } else {
        own
    };
    if tls
        && x.link_sni.is_empty()
        && ib.sni.trim().is_empty()
        && own_name.parse::<std::net::IpAddr>().is_err()
        && !own_name.is_empty()
    {
        x.link_sni = own_name;
    }
    let base = if ib.remark.is_empty() {
        ib.protocol.clone()
    } else {
        ib.remark.clone()
    };
    // the tunnel copy: the Iran flag first, then the arrow to where it leaves
    let name = format!("🇮🇷→{}", base);
    x.remark = name.clone();
    let l = link_with(s, &x, u, "")?;
    Some((name, l))
}

/// (name, link) of an inbound's copy through its server's CDN domain: None when the inbound's CDN switch
/// is off, its server has no CDN domain, or the inbound cannot go through a CDN (`cdn_unfit`).
pub(super) fn link_cdn(s: &XraySettings, ib: &Inbound, u: &User) -> Option<(String, String)> {
    // with its own CDN address the main link already goes through the CDN
    if !ib.cdn || !ib.cdn_address.trim().is_empty() {
        return None;
    }
    let cdn = server_cdn(s, &ib.server);
    if cdn.is_empty() || !cdn_unfit(ib, &cdn).is_empty() {
        return None;
    }
    let mut x = ib.clone();
    x.link_host = cdn.clone();
    x.link_port = 0;
    x.link_tls = false;
    if ib.network != "grpc" {
        x.host = cdn.clone();
    }
    if ib.security == "tls" {
        x.link_sni = cdn.clone();
        // the CDN speaks WebSocket only over HTTP/1.1; the rest: what the client picks
        x.alpn = if ["ws", "httpupgrade"].contains(&ib.network.as_str()) {
            "http/1.1".into()
        } else {
            String::new()
        };
    }
    let base = if ib.remark.is_empty() {
        ib.protocol.clone()
    } else {
        ib.remark.clone()
    };
    let name = format!("{} · CDN", base);
    x.remark = name.clone();
    let l = link_with(s, &x, u, "")?;
    Some((name, l))
}

/// Each link carries where its traffic leaves to the internet (exit_cc, exit_city, exit_lat,
/// exit_lon), so the app can name it by its place and put it on the map before the first connect.
pub fn sub_info(app: &App, u: &User) -> Value {
    let v: Vec<Value> = links_meta(app, u)
        .into_iter()
        .map(|m| {
            // via and group: the app puts each link in its tunnel or direct cell, the two of one inbound on one row
            let mut x = json!({ "name": m.name, "link": m.link, "via": m.via, "group": m.group });
            if let (Some(o), Some(e)) = (
                x.as_object_mut(),
                crate::exitgeo::fields(app, &crate::exitgeo::xray_key(&m.server)).as_object(),
            ) {
                o.extend(e.clone());
            }
            x
        })
        .collect();
    if v.is_empty() {
        Value::Null
    } else {
        json!(v)
    }
}

/// (server id, host) of where the traffic of each Xray server that has a link leaves to the
/// internet: the host of the default outbound when everything goes on to another server, else the
/// server itself.
pub fn exit_hosts(app: &App) -> Vec<(String, String)> {
    let s = runnable(app);
    if !s.on {
        return vec![];
    }
    let via = s
        .outs
        .iter()
        .find(|o| !s.default_out.is_empty() && o.tag == s.default_out)
        .and_then(|o| match o.kind.as_str() {
            "socks" | "http" => Some(o.address.trim().to_string()),
            "wireguard" => host_and_port(&o.more.wg_endpoint).map(|x| x.0),
            "link" if !o.link.trim().starts_with("vmess://") => Some(crate::exitgeo::host_of_url(
                o.link.trim().split('?').next().unwrap_or(""),
            )),
            _ => None,
        });
    s.servers
        .iter()
        .filter(|x| {
            s.inbounds
                .iter()
                .any(|ib| ib.enabled && ib.server == x.server)
        })
        .map(|x| {
            let own = if x.server == "local" {
                app.env
                    .get("DOMAIN")
                    .cloned()
                    .unwrap_or_default()
                    .trim()
                    .to_string()
            } else {
                crate::agents::seen_ip(&x.server).unwrap_or_else(|| x.address.trim().to_string())
            };
            (
                x.server.clone(),
                via.clone().filter(|h| !h.is_empty()).unwrap_or(own),
            )
        })
        .collect()
}
