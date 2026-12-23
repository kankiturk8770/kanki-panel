//! What an account may use on which server, and the address it dials there
use super::*;

/// The tier a plan sells (3.78): 'basic' (the V2Ray link), 'pro' (+ AmneziaVPN / WireGuard) or 'vip' (everything, the
/// default); the names before 3.78 ('v2ray', 'game') read as their tier
pub fn plan_service(s: &str) -> String {
    crate::access::Tier::of_service(s).as_str().to_string()
}

/// "<prefix>-<id>-<code>": new links use the kanki prefix, links made by older versions keep working
pub(crate) fn parse_code(code: &str) -> Option<(i64, String)> {
    let (prefix, rest) = code.split_once('-')?;
    if prefix.is_empty() || !prefix.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let (id, c) = rest.split_once('-')?;
    Some((id.parse().ok()?, c.to_string()))
}

pub(super) fn hy2_uri(app: &App, u: &User, n: &Node) -> Option<String> {
    hy2_link(app, u, n, None)
}

/// The Hysteria2 link, straight to the server or through its tunnel (`tw`)
pub(super) fn hy2_link(
    app: &App,
    u: &User,
    n: &Node,
    tw: Option<&crate::twin::Twin>,
) -> Option<String> {
    let info = node_info(n);
    let port = info["hy2_port"].as_str().unwrap_or("");
    // a server whose Hysteria2 is switched off (or not run by its role), or an account that is not active, gives
    // no Hysteria2 link
    if !u.active()
        || port.is_empty()
        || !u.has_proto("hy2")
        || crate::cores::is_off(app, &n.id, "hy2")
    {
        return None;
    }
    let mut q = vec![];
    let mut sni = info["hy2_sni"].as_str().unwrap_or("").to_string();
    // through the tunnel the address is the Iran one: the certificate is still the server's own name
    let ep = endpoint(app, n);
    if sni.is_empty()
        && tw.is_some()
        && ep.parse::<std::net::IpAddr>().is_err()
        && !ep.contains(':')
    {
        sni = ep.clone();
    }
    if !sni.is_empty() {
        q.push(format!("sni={}", sni));
    }
    if info["hy2_insecure"].as_str() == Some("1") {
        q.push("insecure=1".into());
        // 4.3: no authority signed it, but it is this one and no other
        if let Some(pin) = info["hy2_pin"].as_str().filter(|p| !p.is_empty()) {
            q.push(format!("pinSHA256={}", pin));
        }
    }
    // (a server from before 4.3 says nothing of the kind: it is Salamander)
    let obfs = info["hy2_obfs"].as_str().unwrap_or("");
    match info["hy2_obfs_type"].as_str().unwrap_or("salamander") {
        "none" => {}
        kind if !obfs.is_empty() => {
            q.push(format!("obfs={}&obfs-password={}", pct(kind), pct(obfs)))
        }
        _ => {}
    }
    // hopping over ports: only straight to the server (a tunnel brings one port)
    if let Some(hop) = info["hy2_hop"].as_str().filter(|h| !h.is_empty()) {
        if tw.is_none() && !crate::direct::through_tunnel(app, n) {
            q.push(format!("mport={}", hop));
        }
    }
    let (addr, name) = match tw {
        Some(t) => (
            t.addr(t.port(app, port.parse().unwrap_or(0), false)),
            format!("{} (Tunnel)", n.name),
        ),
        None => (host_port(&ep, port), n.name.clone()),
    };
    // no empty "?": some iPhone apps (V2Box, Streisand) refuse a link that ends its address with "/?#"
    let query = if q.is_empty() {
        String::new()
    } else {
        format!("?{}", q.join("&"))
    };
    Some(format!(
        "hysteria2://{}@{}/{}#{}",
        pct(&crate::creds::hy2_pass(u)),
        addr,
        query,
        pct(&name)
    ))
}

/// `host:port`; an IPv6 address goes in brackets, or the apps read its last group as the port
pub(crate) fn host_port(host: &str, port: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{}]:{}", host, port)
    } else {
        format!("{}:{}", host, port)
    }
}

pub fn user_nodes(app: &App, u: &User) -> Vec<Node> {
    app.db
        .nodes()
        .into_iter()
        .filter(|n| n.usable() && app.db.serves(u, n, app.db.drain_keep(n).as_ref()))
        .collect()
}

/// Which protocols this user can actually use on this node. WireGuard only when the server is
/// reached through a tunnel: plain WireGuard straight to a server abroad does not pass in Iran.
pub fn node_protos(app: &App, u: &User, n: &Node) -> Vec<&'static str> {
    let info = node_info(n);
    let mut v = vec![];
    let has = |k: &str| info[k].as_str().map(|s| !s.is_empty()).unwrap_or(false);
    let on = |c: &str| !crate::cores::is_off(app, &n.id, c);
    if u.has_proto("wg") && has("wg_pub") && on("wg") && crate::direct::through_tunnel(app, n) {
        v.push("wireguard");
    }
    if u.has_proto("awg") && has("awg_pub") && on("awg") {
        v.push("amneziawg");
    }
    if u.has_proto("hy2") && has("hy2_port") && on("hy2") {
        v.push("hysteria2");
    }
    v
}

/// What a server's second entry (its configs through the tunnel) offers this user: each protocol whose
/// core has an Iran address (its own, or the server's tunnel on the Servers page).
/// WireGuard is here even when the main entry has none: through the tunnel it passes.
pub fn twin_protos(app: &App, u: &User, n: &Node) -> Vec<&'static str> {
    let info = node_info(n);
    let has = |k: &str| info[k].as_str().map(|s| !s.is_empty()).unwrap_or(false);
    // each core through its own Iran address, else the server's; none when the main entry already points at
    // that same address (its configs would be listed twice)
    let main = crate::direct::through_tunnel(app, n).then(|| host_of_endpoint(&endpoint(app, n)));
    let tun = |c: &str| {
        crate::twin::of_node_core(app, n, c)
            .is_some_and(|t| main.as_deref() != Some(host_of_endpoint(&t.host).as_str()))
    };
    let mut v = vec![];
    let on = |c: &str| !crate::cores::is_off(app, &n.id, c);
    // plain WireGuard through the Iran tunnel can be switched off for everyone (3.58.1): from abroad its handshake
    // was not answered while AmneziaWG on the same tunnel was (Iran's filtering of plain WireGuard is the likely cause)
    let wg_tunnel = app.db.get("wg_tunnel_on") != "0";
    if u.has_proto("wg") && has("wg_pub") && on("wg") && wg_tunnel && tun("wg") {
        v.push("wireguard");
    }
    if u.has_proto("awg") && has("awg_pub") && on("awg") && tun("awg") {
        v.push("amneziawg");
    }
    if u.has_proto("hy2") && has("hy2_port") && on("hy2") && tun("hy2") {
        v.push("hysteria2");
    }
    v
}

/// The host of an endpoint («host», «host:port», «[v6]:port»), lowercased, for telling two addresses apart
pub fn host_of_endpoint(ep: &str) -> String {
    let ep = ep.trim();
    let h = if let Some(r) = ep.strip_prefix('[') {
        r.split(']').next().unwrap_or("")
    } else if ep.matches(':').count() == 1 {
        ep.split(':').next().unwrap_or("")
    } else {
        ep
    };
    h.trim_end_matches('.').to_ascii_lowercase()
}

/// { protocol: "tunnel" | "direct" } of one subscription entry (`twin`: the copies through the tunnel)
pub(super) fn via_proto(app: &App, n: &Node, protos: &[&str], twin: bool) -> Value {
    let ep = if crate::direct::through_tunnel(app, n) {
        "tunnel"
    } else {
        "direct"
    };
    let m: serde_json::Map<String, Value> = protos
        .iter()
        .map(|p| (p.to_string(), json!(if twin { "tunnel" } else { ep })))
        .collect();
    Value::Object(m)
}

/// The name of a server's second entry in the app
pub fn twin_name(app: &App, n: &Node) -> String {
    crate::twin::name_of_node(app, n).unwrap_or_else(|| crate::twin::named(&n.name, ""))
}

/// id of the second (through the tunnel) entry of a server in the subscription data
pub const TUNNEL_SUFFIX: &str = "@tunnel";

/// The exit country's English name for the page («Germany»; the code when it is not in the list)
pub(super) fn country_label(cc: &str) -> String {
    let c = cc.trim().to_ascii_uppercase();
    match c.as_str() {
        "" => "Server".into(),
        "NL" => "Netherlands".into(),
        "GB" => "United Kingdom".into(),
        "CH" => "Switzerland".into(),
        "SA" => "Saudi Arabia".into(),
        "HK" => "Hong Kong".into(),
        "MK" => "North Macedonia".into(),
        _ => wg_country(&c).map(|x| x.to_string()).unwrap_or(c),
    }
}

/// The V2Ray links of an account by exit country, in the order they first come: one Hysteria2 link a server
/// (through its tunnel when it has one, as `v2_links`) and every Xray link
pub(crate) fn v2_groups(app: &App, u: &User) -> Vec<(String, Vec<String>)> {
    let mut g: Vec<(String, Vec<String>)> = vec![];
    let mut push = |cc: String, l: String| match g.iter_mut().find(|x| x.0 == cc) {
        Some(x) => x.1.push(l),
        None => g.push((cc, vec![l])),
    };
    for n in user_nodes(app, u) {
        let tw = crate::twin::of_node_core(app, &n, "hy2");
        let hy = if twin_protos(app, u, &n).contains(&"hysteria2") {
            hy2_link(app, u, &n, tw.as_ref())
        } else {
            None
        };
        if let Some(l) = hy.or_else(|| hy2_uri(app, u, &n)) {
            push(crate::exitgeo::cc(app, &n.id).to_ascii_uppercase(), l);
        }
    }
    for (l, cc, _) in crate::xray::panel::user_links_geo(app, u) {
        push(cc.to_ascii_uppercase(), l);
    }
    g
}

/// 3.82: the exit countries of the servers that serve a tier (enabled, taking users, tagged for the tier in
/// `allowed_tiers` and running at least one of its cores), each once, in the panel's order: (code, flag, Persian name)
pub(crate) fn tier_locations(app: &App, t: crate::access::Tier) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = vec![];
    for n in app.db.nodes() {
        let role = n.role();
        if !n.enabled
            || !role.serves_users()
            || !n.takes(t)
            || !t.strict_protocols().iter().any(|p| role.allows(p))
        {
            continue;
        }
        let cc = crate::exitgeo::cc(app, &n.id).to_ascii_uppercase();
        if cc.len() != 2 || cc == "IR" || out.iter().any(|x| x.0 == cc) {
            continue;
        }
        out.push((cc.clone(), crate::amnezia::flag(&cc), country_fa(&cc)));
    }
    out
}

/// 3.80: the exit country's Persian name for the page («هلند»; its English name when it is not in the list)
pub(crate) fn country_fa(cc: &str) -> String {
    const C: &[(&str, &str)] = &[
        ("TR", "ترکیه"),
        ("DE", "آلمان"),
        ("NL", "هلند"),
        ("SE", "سوئد"),
        ("GB", "انگلیس"),
        ("FI", "فنلاند"),
        ("FR", "فرانسه"),
        ("US", "آمریکا"),
        ("CA", "کانادا"),
        ("AE", "امارات"),
        ("IR", "ایران"),
        ("AM", "ارمنستان"),
        ("RU", "روسیه"),
        ("PL", "لهستان"),
        ("AT", "اتریش"),
        ("CH", "سوئیس"),
        ("IT", "ایتالیا"),
        ("ES", "اسپانیا"),
        ("RO", "رومانی"),
        ("BG", "بلغارستان"),
        ("LV", "لتونی"),
        ("LT", "لیتوانی"),
        ("EE", "استونی"),
        ("NO", "نروژ"),
        ("DK", "دانمارک"),
        ("CZ", "چک"),
        ("HU", "مجارستان"),
        ("GR", "یونان"),
        ("CY", "قبرس"),
        ("GE", "گرجستان"),
        ("AZ", "آذربایجان"),
        ("KZ", "قزاقستان"),
        ("JP", "ژاپن"),
        ("SG", "سنگاپور"),
        ("HK", "هنگ‌کنگ"),
        ("IN", "هند"),
        ("PT", "پرتغال"),
        ("BE", "بلژیک"),
        ("IE", "ایرلند"),
        ("LU", "لوکزامبورگ"),
        ("UA", "اوکراین"),
        ("RS", "صربستان"),
        ("QA", "قطر"),
        ("OM", "عمان"),
        ("IQ", "عراق"),
        ("BH", "بحرین"),
        ("SA", "عربستان"),
        ("KR", "کره جنوبی"),
        ("AU", "استرالیا"),
        ("MD", "مولداوی"),
        ("IS", "ایسلند"),
        ("SK", "اسلواکی"),
        ("SI", "اسلوونی"),
        ("HR", "کرواسی"),
        ("AL", "آلبانی"),
        ("MK", "مقدونیه"),
    ];
    let c = cc.trim().to_ascii_uppercase();
    match C.iter().find(|x| x.0 == c) {
        Some(x) => x.1.to_string(),
        None if c.is_empty() => "سرور".into(),
        None => country_label(&c),
    }
}

/// The links of the combined subscription: one Hysteria2 link per server (through its tunnel when it has one)
/// and every Xray link
pub(crate) fn v2_links(app: &App, u: &User) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    // an account that is not active (off, run out, over its data) gets no link
    if !u.active() {
        return lines;
    }
    for n in user_nodes(app, u) {
        let tw = crate::twin::of_node_core(app, &n, "hy2");
        let hy = if twin_protos(app, u, &n).contains(&"hysteria2") {
            hy2_link(app, u, &n, tw.as_ref())
        } else {
            None
        };
        lines.extend(hy.or_else(|| hy2_uri(app, u, &n)));
    }
    lines.extend(
        crate::xray::panel::user_links(app, u)
            .into_iter()
            .map(|x| x.1),
    );
    lines
}

/// The account's one link (4.2: one for everything): a V2Ray app gets the subscription from it and keeps it up to date,
/// a browser the account's page. Hashed (3.65): the code itself never goes into a URL a proxy or CDN may log.
pub fn account_link(app: &App, u: &User) -> String {
    format!(
        "{}/sub/h/{}",
        sub_origin(app),
        crate::sublink::hash_of(app, u)
    )
}

/// Every standard link of a user for other apps (Hysteria2 and WireGuard URIs, then Xray)
pub(crate) fn other_app_links(app: &App, u: &User) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    if !u.active() {
        return lines;
    }
    for n in user_nodes(app, u) {
        if let Some(h) = hy2_uri(app, u, &n) {
            lines.push(h);
        }
        // WireGuard only through a tunnel (see node_protos)
        if node_protos(app, u, &n).contains(&"wireguard") {
            if let Some(w) = wg_uri(app, u, &n, None) {
                lines.push(w);
            }
        }
        // the copies through the server's tunnel
        let tp = twin_protos(app, u, &n);
        if tp.contains(&"hysteria2") {
            lines.extend(hy2_link(
                app,
                u,
                &n,
                crate::twin::of_node_core(app, &n, "hy2").as_ref(),
            ));
        }
        if tp.contains(&"wireguard") {
            lines.extend(wg_uri(
                app,
                u,
                &n,
                crate::twin::of_node_core(app, &n, "wg").as_ref(),
            ));
        }
    }
    lines.extend(
        crate::xray::panel::user_links(app, u)
            .into_iter()
            .map(|x| x.1),
    );
    lines
}

/// The WireGuard link, to the server's endpoint or through its tunnel (`tw`)
pub(super) fn wg_uri(
    app: &App,
    u: &User,
    n: &Node,
    tw: Option<&crate::twin::Twin>,
) -> Option<String> {
    if !u.active() || !u.has_proto("wg") || crate::cores::is_off(app, &n.id, "wg") {
        return None;
    }
    let c = crate::formats::WgConf::of(app, u, n, false, tw).ok()?;
    let through = if tw.is_some() { "-tunnel" } else { "" };
    Some(c.uri(&format!("{}-{}{}", n.name, u.username, through)))
}

/// A name that repeats gets « 2», « 3» … (two Xray inbounds of one server stay apart in the app)
pub(super) fn unique_names(list: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    list.into_iter()
        .map(|(name, v)| {
            let n = seen.entry(name.clone()).or_insert(0);
            *n += 1;
            (
                if *n == 1 {
                    name
                } else {
                    format!("{} {}", name, n)
                },
                v,
            )
        })
        .collect()
}
