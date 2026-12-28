//! The Xray config of a server, made from the settings and the users who are on it.
use super::*;

pub(super) fn xray_users(app: &App) -> Vec<User> {
    app.db
        .users()
        .into_iter()
        .filter(|u| u.active() && u.has_proto("xray"))
        .collect()
}

/// Does user `u` get Xray server `sid`: their own list of servers names it, or they have none and it takes their tier.
/// 4.0: before, the list was read for WireGuard, AmneziaWG and Hysteria2 only, and Xray went to everyone
pub(super) fn on_server(node: Option<&crate::db::Node>, u: &User) -> bool {
    node.is_none_or(|n| u.takes_server(n))
}

/// The VPN node next to Xray server `sid` (its row carries who the server is for)
pub(super) fn node_beside(app: &App, sid: &str) -> Option<crate::db::Node> {
    if sid == "local" {
        return app.db.node("local");
    }
    let node = crate::agents::servers(app)
        .into_iter()
        .find(|s| s.id == sid)?
        .node;
    app.db.node(&node)
}

/// Xray's users on server `sid`. An Err is never «nobody»: its config would throw everyone out
pub(super) fn users_on(app: &App, sid: &str) -> Result<Vec<User>, String> {
    let node = node_beside(app, sid);
    let mut l = app.db.read_users()?;
    l.retain(|u| u.active() && u.has_proto("xray") && on_server(node.as_ref(), u));
    Ok(l)
}

/// Once (4.0): an account with its own list of servers had Xray everywhere, whatever the list said. The servers that
/// run Xray now are added to those lists, so nobody loses a config they use
pub fn lists_follow_once(app: &App) {
    const DONE: &str = "mig_400_xray_lists";
    if app.db.get(DONE) == "1" {
        return;
    }
    let nodes: Vec<String> = settings(app)
        .servers
        .iter()
        .filter_map(|x| node_beside(app, &x.server))
        .map(|n| n.id)
        .collect();
    for u in app
        .db
        .users()
        .into_iter()
        .filter(|u| u.explicit_nodes() && u.has_proto("xray"))
    {
        let mut l: Vec<&str> = u
            .nodes
            .split(',')
            .map(|x| x.trim())
            .filter(|x| !x.is_empty())
            .collect();
        let had = l.len();
        for n in &nodes {
            if !l.contains(&n.as_str()) {
                l.push(n);
            }
        }
        if l.len() == had {
            continue;
        }
        if let Err(e) = app.db.exec(
            "UPDATE users SET nodes=?1 WHERE id=?2",
            &[&l.join(","), &u.id],
        ) {
            eprintln!("xray: the server list of user {}: {}", u.id, e);
            return;
        }
    }
    app.db.set(DONE, "1");
}

pub(super) fn clients(ib: &Inbound, users: &[User]) -> Vec<Value> {
    users
        .iter()
        .filter(|u| ib.only.is_empty() || ib.only.contains(&u.id))
        .map(|u| {
            let email = format!("u{}", u.id);
            match ib.protocol.as_str() {
                "vless" => {
                    let mut c = json!({ "id": crate::creds::xray_uuid(u), "email": email });
                    if !ib.flow.is_empty() && ib.network == "tcp" && ib.security != "none" {
                        c["flow"] = json!(ib.flow);
                    }
                    c
                }
                "vmess" => json!({ "id": crate::creds::xray_uuid(u), "email": email }),
                "trojan" => json!({ "password": crate::creds::xray_pass(u), "email": email }),
                _ => {
                    if is_2022(&ib.ss_method) {
                        json!({ "password": ss_user_key(u, &ib.ss_method), "email": email })
                    } else {
                        json!({ "method": ib.ss_method, "password": crate::creds::xray_pass(u), "email": email })
                    }
                }
            }
        })
        .collect()
}

pub(super) fn pem_lines(p: &str) -> Vec<String> {
    p.lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

pub(super) fn stream(ib: &Inbound) -> Value {
    let mut st =
        json!({ "network": if ib.network.is_empty() { "tcp" } else { ib.network.as_str() } });
    let path = if ib.path.is_empty() {
        "/".to_string()
    } else {
        ib.path.clone()
    };
    match ib.network.as_str() {
        "ws" => {
            st["wsSettings"] = json!({ "path": path, "host": ib.host });
            if ib.heartbeat > 0 {
                st["wsSettings"]["heartbeatPeriod"] = json!(ib.heartbeat);
            }
        }
        "httpupgrade" => st["httpupgradeSettings"] = json!({ "path": path, "host": ib.host }),
        "xhttp" => {
            st["xhttpSettings"] = json!({ "path": path, "host": ib.host, "mode": if ib.mode.is_empty() { "auto" } else { ib.mode.as_str() } });
            if !ib.x_padding.trim().is_empty() {
                st["xhttpSettings"]["xPaddingBytes"] = json!(ib.x_padding.trim());
            }
        }
        "grpc" => st["grpcSettings"] = json!({ "serviceName": ib.service }),
        // Xray 26 removed the mKCP seed and header (now "finalmask"): plain mKCP
        "kcp" => {
            let mut k = json!({});
            // mtu: the whole datagram stays under the mobile network's 1380 (+ IPv4 20 + UDP 8)
            for (name, v) in [
                ("mtu", ib.kcp_mtu.min(1352)),
                ("tti", ib.kcp_tti),
                ("uplinkCapacity", ib.kcp_up),
                ("downlinkCapacity", ib.kcp_down),
            ] {
                if v > 0 {
                    k[name] = json!(v);
                }
            }
            if ib.kcp_cong {
                k["congestion"] = json!(true);
            }
            st["kcpSettings"] = k;
        }
        _ => {
            if ib.header == "http" {
                st["tcpSettings"] = json!({ "header": { "type": "http", "request": { "path": [path], "headers": { "Host": list(&ib.host) } } } });
            }
        }
    }
    match ib.security.as_str() {
        "tls" => {
            st["security"] = json!("tls");
            let cert = if ib.acme {
                let (c, k) = crate::certbot::files(ib.sni.trim());
                json!({ "certificateFile": c, "keyFile": k })
            } else if !ib.cert_file.trim().is_empty() {
                json!({ "certificateFile": ib.cert_file.trim(), "keyFile": ib.key_file.trim() })
            } else {
                json!({ "certificate": pem_lines(&ib.cert), "key": pem_lines(&ib.key) })
            };
            st["tlsSettings"] = json!({
                "serverName": ib.sni,
                "alpn": server_alpn(ib),
                "certificates": [cert],
            });
            if !ib.tls_min.is_empty() {
                st["tlsSettings"]["minVersion"] = json!(ib.tls_min);
            }
            if ib.reject_sni {
                st["tlsSettings"]["rejectUnknownSni"] = json!(true);
            }
        }
        "reality" => {
            st["security"] = json!("reality");
            st["realitySettings"] = json!({
                "show": false, "dest": ib.dest, "xver": ib.xver, "serverNames": list(&ib.names),
                "privateKey": ib.private, "shortIds": list(&ib.short_ids),
            });
            for k in ["limitFallbackUpload", "limitFallbackDownload"] {
                st["realitySettings"][k] = json!({ "afterBytes": FALLBACK_AFTER, "bytesPerSec": FALLBACK_RATE, "burstBytesPerSec": FALLBACK_BURST });
            }
            if ib.max_time_diff > 0 {
                st["realitySettings"]["maxTimeDiff"] = json!(ib.max_time_diff);
            }
            if !ib.min_client.is_empty() {
                st["realitySettings"]["minClientVer"] = json!(ib.min_client);
            }
        }
        _ => {}
    }
    let mut sock = serde_json::Map::new();
    if ib.network != "kcp" {
        for (k, on) in [
            ("acceptProxyProtocol", ib.proxy_protocol),
            ("tcpFastOpen", ib.tfo),
            ("tcpMptcp", ib.mptcp),
        ] {
            if on {
                sock.insert(k.into(), json!(true));
            }
        }
        if ib.user_timeout > 0 {
            sock.insert("tcpUserTimeout".into(), json!(ib.user_timeout));
        }
    }
    if !sock.is_empty() {
        st["sockopt"] = Value::Object(sock);
    }
    // through a CDN the address Xray sees is the CDN's, shared by many users: the connection limit (which
    // counts devices by address) would count edges, not phones. Behind Cloudflare its header carries the
    // user's address. 3.85: anyone who reaches the port directly could write that header too, so it is
    // trusted only on a CDN-only inbound, whose port the agent opens to the CDN alone (`cdn_ports`).
    if cdn_trusted(ib) {
        if !st["sockopt"].is_object() {
            st["sockopt"] = json!({});
        }
        st["sockopt"]["trustedXForwardedFor"] = json!(["CF-Connecting-IP"]);
    }
    into_stream(ib, &mut st);
    st
}

/// The ALPN a TLS inbound answers with. WebSocket and HTTPUpgrade start as an HTTP/1.1 request: a server that also
/// offers h2 gets it picked by every browser-like client, and the upgrade then fails
pub(super) fn server_alpn(ib: &Inbound) -> Vec<String> {
    if matches!(ib.network.as_str(), "ws" | "httpupgrade") {
        vec!["http/1.1".into()]
    } else if ib.alpn.is_empty() {
        vec!["h2".into(), "http/1.1".into()]
    } else {
        list(&ib.alpn)
    }
}

pub(super) fn fallbacks_json(ib: &Inbound) -> Vec<Value> {
    ib.fallbacks
        .iter()
        .filter(|f| !f.dest.trim().is_empty())
        .map(|f| {
            let d = f.dest.trim();
            let mut v = json!({ "dest": d.parse::<u16>().map(|p| json!(p)).unwrap_or(json!(d)) });
            if !f.name.trim().is_empty() {
                v["name"] = json!(f.name.trim());
            }
            if !f.alpn.trim().is_empty() {
                v["alpn"] = json!(f.alpn.trim());
            }
            if !f.path.trim().is_empty() {
                v["path"] = json!(f.path.trim());
            }
            if f.xver > 0 {
                v["xver"] = json!(f.xver);
            }
            v
        })
        .collect()
}

/// How long a client may resume its session without a new handshake, as Xray writes it
pub(super) const ENC_RESUME: &str = "600s";
/// The looks of VLESS' encryption on the wire
pub(super) const ENC_MODES: &[&str] = &["native", "xorpub", "random"];

/// The server's `decryption` and the links' `encryption` value of a VLESS inbound ("none" without it)
pub(super) fn vless_enc(ib: &Inbound) -> (String, String) {
    if ib.vless_enc.is_empty() || ib.enc_private.is_empty() || ib.enc_public.is_empty() {
        return ("none".into(), "none".into());
    }
    let of =
        |time: &str, key: &str| format!("mlkem768x25519plus.{}.{}.{}", ib.vless_enc, time, key);
    (of(ENC_RESUME, &ib.enc_private), of("0rtt", &ib.enc_public))
}

pub(super) fn inbound_json(ib: &Inbound, users: &[User]) -> Value {
    if let Some((protocol, settings)) = own_settings(ib) {
        let mut v = with_edges(ib, protocol, settings);
        into_inbound(ib, &mut v);
        return v;
    }
    let cl = clients(ib, users);
    let mut settings = match ib.protocol.as_str() {
        "vless" => json!({ "clients": cl, "decryption": vless_enc(ib).0 }),
        "shadowsocks" if is_2022(&ib.ss_method) => {
            json!({ "method": ib.ss_method, "password": ib.ss_key, "clients": cl, "network": "tcp,udp" })
        }
        "shadowsocks" => json!({ "clients": cl, "network": "tcp,udp" }),
        _ => json!({ "clients": cl }),
    };
    let fb = fallbacks_json(ib);
    if !fb.is_empty()
        && (ib.protocol == "vless" || ib.protocol == "trojan")
        && ib.network == "tcp"
        && ib.security != "reality"
    {
        settings["fallbacks"] = json!(fb);
    }
    let mut v = with_edges(ib, &ib.protocol, settings);
    into_inbound(ib, &mut v);
    v
}

/// An inbound around its `settings`: where it listens, its transport, what is looked at in the traffic
fn with_edges(ib: &Inbound, protocol: &str, settings: Value) -> Value {
    let listen = if ib.listen.trim().is_empty() {
        "0.0.0.0"
    } else {
        ib.listen.trim()
    };
    let mut v = json!({ "tag": format!("in-{}", ib.id), "listen": listen, "port": ib.port, "protocol": protocol, "settings": settings, "streamSettings": stream(ib) });
    if ib.sniffing {
        let dest: Vec<String> = if ib.sniff_dest.is_empty() {
            vec!["http".into(), "tls".into(), "quic".into()]
        } else {
            ib.sniff_dest.clone()
        };
        v["sniffing"] =
            json!({ "enabled": true, "destOverride": dest, "routeOnly": !ib.sniff_override });
        if ib.sniff_meta {
            v["sniffing"]["metadataOnly"] = json!(true);
        }
    }
    v
}

/// 3.85: also the unspecified IPv6 address and NAT64 (a way to an IPv4 address the IPv4 rules block).
/// 3.85.1: never `::ffff:0:0/96`: Xray (Go) reads an IPv4-mapped network as IPv4, so it either refuses the config
/// or blocks every IPv4 address; a mapped address is matched as the IPv4 address it is, so the IPv4 rules cover it.
pub(super) const PRIVATE_NETS: &[&str] = &[
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "fc00::/7",
    "fe80::/10",
    "::1/128",
    "::/128",
    "64:ff9b::/96",
];

/// The server's routing strategy. 3.85: never AsIs: with it a domain that resolves to a private or loopback
/// address is never matched against the IP rules, so it gets past them; IPIfNonMatch resolves every domain no
/// domain rule caught and checks the IP rules too.
pub(super) fn server_strategy(set: &str) -> &str {
    match set {
        "IPOnDemand" => "IPOnDemand",
        _ => "IPIfNonMatch",
    }
}

/// The sections the admin may write by hand: none the panel itself lives on (its API, counters, inbounds, routing, log)
pub(super) const EXTRA_KEYS: [&str; 6] = [
    "dns",
    "fakedns",
    "observatory",
    "burstObservatory",
    "geodata",
    "version",
];

pub fn build_config(s: &XraySettings, sid: &str, users: &[User]) -> Value {
    let inbounds: Vec<Value> = s
        .inbounds
        .iter()
        .filter(|ib| ib.enabled && ib.server == sid)
        .map(|ib| inbound_json(ib, users))
        .collect();
    let mut outbounds = vec![
        json!({ "protocol": "freedom", "tag": "direct", "settings": if s.ipv4 { json!({ "domainStrategy": "UseIPv4" }) } else { json!({}) } }),
        json!({ "protocol": "blackhole", "tag": "block" }),
    ];
    for o in &s.outs {
        if let Ok(v) = out_json(o, s.ipv4, sid) {
            outbounds.push(v);
        }
    }
    if let Ok(Value::Array(extra)) = serde_json::from_str::<Value>(&s.outbounds) {
        // a custom outbound first becomes the default route
        let mut e = extra;
        e.iter_mut().for_each(flat);
        e.extend(outbounds);
        outbounds = e;
    }
    // the chosen default goes first (Xray sends what no rule catches to the first outbound)
    if !s.default_out.is_empty() {
        if let Some(i) = outbounds
            .iter()
            .position(|o| o["tag"].as_str() == Some(s.default_out.as_str()))
        {
            let d = outbounds.remove(i);
            outbounds.insert(0, d);
        }
    }
    let tags: Vec<String> = outbounds
        .iter()
        .filter_map(|o| o["tag"].as_str().map(|t| t.to_string()))
        .collect();
    let (balancers, watch) = balancers_json(s, &tags);
    let shared: Vec<String> = balancers
        .iter()
        .filter_map(|b| b["tag"].as_str().map(str::to_string))
        .collect();
    let (dns, dns_rules) = dns_json(s, &tags);
    let mut rules = vec![json!({ "type": "field", "inboundTag": ["api"], "outboundTag": "api" })];
    rules.extend(dns_rules);
    // the server's own loopback, always (also with «block private networks» off): Xray's control API
    // (127.0.0.1:10085, no password), the panel and the other local services listen there
    rules
        .push(json!({ "type": "field", "ip": ["127.0.0.0/8", "::1/128"], "outboundTag": "block" }));
    rules.push(json!({ "type": "field", "domain": ["full:localhost", "domain:localhost"], "outboundTag": "block" }));
    // 3.68: private and link-local networks (the provider's other machines, cloud metadata at 169.254.169.254)
    // are always blocked for users, whatever «block private networks» says (it is kept for old settings files)
    rules.push(json!({ "type": "field", "ip": PRIVATE_NETS, "outboundTag": "block" }));
    if s.block_bt {
        rules.push(json!({ "type": "field", "protocol": ["bittorrent"], "outboundTag": "block" }));
    }
    if s.block_ads {
        rules.push(json!({ "type": "field", "domain": ["geosite:category-ads-all"], "outboundTag": "block" }));
    }
    rules.extend(malware_rules(s));
    if s.block_ir {
        rules.push(json!({ "type": "field", "domain": ["domain:ir", "geosite:category-ir"], "outboundTag": "block" }));
        rules.push(json!({ "type": "field", "ip": ["geoip:ir"], "outboundTag": "block" }));
    }
    let own: HashSet<&str> = s
        .inbounds
        .iter()
        .filter(|ib| ib.server == sid)
        .map(|ib| ib.id.as_str())
        .collect();
    rules.extend(
        s.rule_list
            .iter()
            .filter_map(|r| rule_json(&rule_on(r, &own)?, &tags, &shared)),
    );
    if let Ok(Value::Array(extra)) = serde_json::from_str::<Value>(&s.rules) {
        rules.extend(extra);
    }
    // a balancer is no outbound that could stand first: as the default it takes what no rule caught
    let by_balancer = shared.contains(&s.default_out);
    if by_balancer {
        rules.push(json!({ "type": "field", "network": "tcp,udp", "balancerTag": s.default_out }));
    }
    let level = if s.log_level.is_empty() {
        "warning"
    } else {
        s.log_level.as_str()
    };
    // (that rule catches every name before it is resolved: only IPOnDemand still holds it against the IP rules)
    let strategy = if by_balancer {
        "IPOnDemand"
    } else {
        server_strategy(&s.domain_strategy)
    };
    let mut cfg = json!({
        "log": if s.access_log { json!({ "loglevel": level }) } else { json!({ "loglevel": level, "access": "none" }) },
        "api": { "tag": "api", "listen": format!("127.0.0.1:{}", crate::xray::API_PORT), "services": ["HandlerService", "StatsService", "RoutingService"] },
        "stats": {},
        "policy": {
            "levels": { "0": { "statsUserUplink": true, "statsUserDownlink": true, "statsUserOnline": true } },
            "system": { "statsInboundUplink": true, "statsInboundDownlink": true },
        },
        "inbounds": inbounds,
        "outbounds": outbounds,
        "routing": { "domainStrategy": strategy, "rules": rules },
    });
    for (k, v, d) in [
        ("handshake", s.handshake, POLICY_DEFAULT.0),
        ("connIdle", s.conn_idle, POLICY_DEFAULT.1),
        ("uplinkOnly", s.uplink_only, POLICY_DEFAULT.2),
        ("downlinkOnly", s.downlink_only, POLICY_DEFAULT.3),
    ] {
        cfg["policy"]["levels"]["0"][k] = json!(if v > 0 { v } else { d });
    }
    if let Some(d) = dns {
        cfg["dns"] = d;
    }
    if !balancers.is_empty() {
        cfg["routing"]["balancers"] = json!(balancers);
    }
    if let Some((k, v)) = watch {
        cfg[k] = v;
    }
    // Xray renews the lists itself, once a week, and reads them again without a restart
    if let Some((ip, site)) = geo_urls(&s.geo) {
        cfg["geodata"] = json!({ "cron": "17 2 * * 1", "outbound": "direct", "assets": [{ "url": ip, "file": "geoip.dat" }, { "url": site, "file": "geosite.dat" }] });
    }
    if !s.extra.is_empty() {
        lay_over(&mut cfg, &s.extra);
    }
    cfg
}
