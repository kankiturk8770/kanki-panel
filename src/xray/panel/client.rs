//! A share link as an Xray outbound, and the whole client config for apps that read one.
use super::*;

pub(super) fn query_map(q: &str) -> HashMap<String, String> {
    q.split('&')
        .filter_map(|kv| {
            let mut it = kv.splitn(2, '=');
            let k = it.next()?.to_string();
            Some((k, crate::util::pct_decode(it.next().unwrap_or(""))))
        })
        .collect()
}

pub(super) fn b64_any(s: &str) -> Option<Vec<u8>> {
    let t = s.trim().replace('-', "+").replace('_', "/");
    let pad = (4 - t.len() % 4) % 4;
    crate::util::b64decode(&format!("{}{}", t, "=".repeat(pad)))
}

pub(super) fn split_host_port(hp: &str) -> Option<(String, u16)> {
    let (h, p) = if let Some(rest) = hp.strip_prefix('[') {
        let i = rest.find(']')?;
        (rest[..i].to_string(), rest[i + 1..].strip_prefix(':')?)
    } else {
        let i = hp.rfind(':')?;
        (hp[..i].to_string(), &hp[i + 1..])
    };
    Some((h, p.parse().ok()?))
}

/// The stream settings a client uses for a link's transport and security.
pub(super) fn client_stream(q: &HashMap<String, String>) -> Result<Value, String> {
    let g = |k: &str| q.get(k).cloned().unwrap_or_default();
    let net = {
        let n = g("type");
        if n.is_empty() {
            "tcp".to_string()
        } else {
            n
        }
    };
    // 3.85: a transport or security Xray would refuse is refused here, with the reason (the config failed later)
    if ![
        "tcp",
        "raw",
        "ws",
        "httpupgrade",
        "xhttp",
        "splithttp",
        "grpc",
        "kcp",
    ]
    .contains(&net.as_str())
    {
        return Err(format!(
            "the link's transport «{}» is not supported",
            net.chars().take(20).collect::<String>()
        ));
    }
    if !["", "none", "tls", "reality"].contains(&g("security").as_str()) {
        return Err("the link's security is not none, tls or reality".into());
    }
    let mut st = json!({ "network": net });
    let path = {
        let p = g("path");
        if p.is_empty() {
            "/".to_string()
        } else {
            p
        }
    };
    match net.as_str() {
        "ws" => st["wsSettings"] = json!({ "path": path, "host": g("host") }),
        "httpupgrade" => st["httpupgradeSettings"] = json!({ "path": path, "host": g("host") }),
        "xhttp" | "splithttp" => {
            st["network"] = json!("xhttp");
            st["xhttpSettings"] = json!({ "path": path, "host": g("host"), "mode": if g("mode").is_empty() { "auto".to_string() } else { g("mode") } });
            // 4.3: what both sides must agree on (its padding, where its parts are)
            if !g("extra").is_empty() {
                match serde_json::from_str::<Value>(&g("extra")) {
                    Ok(Value::Object(m)) => lay_over(&mut st["xhttpSettings"], &m),
                    _ => return Err("the link's XHTTP options (extra) do not read".into()),
                }
            }
        }
        "grpc" => {
            st["grpcSettings"] = json!({ "serviceName": g("serviceName"), "multiMode": g("mode") == "multi", "authority": g("authority") })
        }
        "kcp" => st["kcpSettings"] = json!({}),
        _ => {
            if g("headerType") == "http" {
                st["tcpSettings"] = json!({ "header": { "type": "http", "request": { "path": [path], "headers": { "Host": csv(&g("host")) } } } });
            }
        }
    }
    let fp = {
        let f = g("fp");
        if f.is_empty() {
            "chrome".to_string()
        } else {
            f
        }
    };
    match g("security").as_str() {
        "tls" => {
            let mut t = json!({ "serverName": g("sni"), "fingerprint": fp });
            if !g("alpn").is_empty() {
                t["alpn"] = json!(csv(&g("alpn")));
            }
            if g("allowInsecure") == "1" || g("insecure") == "1" {
                t["allowInsecure"] = json!(true);
            }
            if !g("ech").is_empty() {
                t["echConfigList"] = json!(g("ech"));
            }
            st["security"] = json!("tls");
            st["tlsSettings"] = t;
        }
        "reality" => {
            st["security"] = json!("reality");
            st["realitySettings"] = json!({ "serverName": g("sni"), "fingerprint": fp, "publicKey": g("pbk"), "shortId": g("sid"), "spiderX": g("spx") });
            if !g("pqv").is_empty() {
                st["realitySettings"]["mldsa65Verify"] = json!(g("pqv"));
            }
        }
        _ => {}
    }
    if !g("fm").is_empty() {
        match serde_json::from_str::<Value>(&g("fm")) {
            Ok(v) if v.is_object() => st["finalmask"] = v,
            _ => return Err("the link's masks (fm) do not read".into()),
        }
    }
    Ok(st)
}

/// A share link taken apart, the same way for every kind: what it needs to connect is in `cred` (the id, the password, or
/// "method:password" of Shadowsocks) and, by the names of a vless link, in `q`
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Link {
    /// vless, vmess, trojan, ss or hysteria2
    pub scheme: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub cred: String,
    pub q: HashMap<String, String>,
}

impl Link {
    pub fn get(&self, k: &str) -> &str {
        self.q.get(k).map(String::as_str).unwrap_or("")
    }
}

/// The link with `name` as the one the apps show: after its `#`, in a vmess link inside it
pub fn with_name(link: &str, name: &str) -> String {
    let inside = link
        .strip_prefix("vmess://")
        .and_then(b64_any)
        .and_then(|b| serde_json::from_slice::<serde_json::Map<String, Value>>(&b).ok());
    if let Some(mut v) = inside {
        v.insert("ps".into(), json!(name));
        return format!(
            "vmess://{}",
            b64_std(Value::Object(v).to_string().as_bytes())
        );
    }
    let bare = link.split_once('#').map_or(link, |x| x.0);
    format!("{}#{}", bare, pct(name))
}

/// Takes a vless:// vmess:// trojan:// ss:// hysteria2:// link apart
pub fn read_link(link: &str) -> Result<Link, String> {
    let link = link.trim();
    let bad = || "the link is not a vless, vmess, trojan or ss link".to_string();
    if link.len() > 8192 {
        return Err("the link is too long".into());
    }
    let (scheme, rest) = link.split_once("://").ok_or_else(bad)?;
    let (rest, name) = rest.split_once('#').unwrap_or((rest, ""));
    let name = crate::util::pct_decode(name);
    if scheme == "vmess" {
        let raw = b64_any(rest).ok_or_else(bad)?;
        let j: Value = serde_json::from_slice(&raw).map_err(|_| bad())?;
        let s = |k: &str| match &j[k] {
            Value::String(x) => x.trim().to_string(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        };
        let net = s("net");
        let mut q: HashMap<String, String> = HashMap::new();
        let tls = if s("tls") == "tls" { "tls" } else { "" };
        q.insert("type".into(), net.clone());
        q.insert("security".into(), tls.into());
        for k in ["sni", "fp", "alpn", "mode", "extra", "fm", "ech", "scy"] {
            q.insert(k.into(), s(k));
        }
        if net == "grpc" {
            // 3.85: in a VMess link gRPC's mode is "type" and its authority "host" (they were read as an HTTP header)
            q.insert("serviceName".into(), s("path"));
            q.insert("mode".into(), s("type"));
            q.insert("authority".into(), s("host"));
        } else {
            q.insert("host".into(), s("host"));
            q.insert("headerType".into(), s("type"));
            q.insert("path".into(), s("path"));
        }
        let port: u16 = s("port").parse().ok().filter(|p| *p > 0).ok_or_else(bad)?;
        let (host, cred) = (s("add"), s("id"));
        if host.is_empty() || cred.is_empty() {
            return Err(bad());
        }
        let own = s("ps");
        return Ok(Link {
            scheme: scheme.into(),
            name: if own.is_empty() { name } else { own },
            host,
            port,
            cred,
            q,
        });
    }
    // 3.85: the query is split off first (an '@' in it was taken as the end of the user part)
    let (main, query) = rest.split_once('?').unwrap_or((rest, ""));
    let main = main.trim_end_matches('/');
    let q = query_map(query);
    let place = |hp: &str| {
        split_host_port(hp)
            .filter(|(h, p)| !h.is_empty() && *p > 0)
            .ok_or_else(bad)
    };
    if scheme == "ss" {
        if q.get("plugin").is_some_and(|p| !p.is_empty()) {
            return Err("Shadowsocks links with a plugin are not supported".into());
        }
        // SIP002 (method:password in base64 or plain, then @host:port), or the old whole-base64 form
        let text = |x: &str| String::from_utf8(b64_any(x).ok_or_else(bad)?).map_err(|_| bad());
        let (cred, hp) = match main.rsplit_once('@') {
            Some((ui, hp)) => {
                let ui = crate::util::pct_decode(ui);
                (
                    if ui.contains(':') { ui } else { text(&ui)? },
                    hp.to_string(),
                )
            }
            None => {
                let all = text(main)?;
                let (ui, hp) = all.rsplit_once('@').ok_or_else(bad)?;
                (ui.to_string(), hp.to_string())
            }
        };
        let (host, port) = place(&hp)?;
        if !cred
            .split_once(':')
            .is_some_and(|(m, p)| !m.is_empty() && !p.is_empty())
        {
            return Err(bad());
        }
        return Ok(Link {
            scheme: scheme.into(),
            name,
            host,
            port,
            cred,
            q,
        });
    }
    let scheme = if scheme == "hy2" { "hysteria2" } else { scheme };
    if !["vless", "trojan", "hysteria2"].contains(&scheme) {
        return Err(bad());
    }
    let (userinfo, hp) = main.rsplit_once('@').ok_or_else(bad)?;
    let (host, port) = place(hp)?;
    let cred = crate::util::pct_decode(userinfo);
    if cred.trim().is_empty() {
        return Err(bad());
    }
    if q.get("security").is_some_and(|x| x == "reality") {
        let key = q.get("pbk").and_then(|k| b64_any(k));
        if key.is_none_or(|k| k.len() != 32) {
            return Err("the REALITY public key (pbk) in the link is not valid".into());
        }
    }
    Ok(Link {
        scheme: scheme.into(),
        name,
        host,
        port,
        cred,
        q,
    })
}

/// Turn a vless:// vmess:// trojan:// ss:// link into an Xray outbound (for chaining to another server).
pub fn link_outbound(link: &str) -> Result<Value, String> {
    let l = read_link(link)?;
    let or = |k: &str, d: &str| match l.get(k) {
        "" => d.to_string(),
        v => v.to_string(),
    };
    Ok(match l.scheme.as_str() {
        "vmess" => json!({
            "protocol": "vmess",
            "settings": { "address": l.host, "port": l.port, "id": l.cred, "security": or("scy", "auto") },
            "streamSettings": client_stream(&l.q)?,
        }),
        "ss" => {
            let (method, pass) = l.cred.split_once(':').unwrap_or_default();
            json!({ "protocol": "shadowsocks", "settings": { "address": l.host, "port": l.port, "method": method, "password": pass } })
        }
        "vless" => {
            let mut s = json!({ "address": l.host, "port": l.port, "id": l.cred, "encryption": or("encryption", "none") });
            if !l.get("flow").is_empty() {
                s["flow"] = json!(l.get("flow"));
            }
            json!({ "protocol": "vless", "settings": s, "streamSettings": client_stream(&l.q)? })
        }
        "trojan" => {
            json!({ "protocol": "trojan", "settings": { "address": l.host, "port": l.port, "password": l.cred }, "streamSettings": client_stream(&l.q)? })
        }
        _ => return Err("the link is not a vless, vmess, trojan or ss link".into()),
    })
}

/// Where the older form of an outbound's settings keeps its server: (protocols, the list of servers)
const NESTED: &[(&[&str], &str)] = &[
    (&["vless", "vmess"], "vnext"),
    (&["trojan", "shadowsocks", "socks", "http"], "servers"),
];

/// An outbound written by hand in the older form (`vnext`, `servers`, `mux`) as Xray takes it: the server and the user right
/// in `settings` (since 25.9; since 26.12 the only form), shared connections in `settings.multiplex` (VLESS and VMess)
pub(super) fn flat(o: &mut Value) {
    let protocol = o["protocol"].as_str().unwrap_or("").to_string();
    let Some((_, list)) = NESTED.iter().find(|x| x.0.contains(&protocol.as_str())) else {
        return;
    };
    if let Some(s) = o["settings"].as_object_mut() {
        if let Some(Value::Array(servers)) = s.remove(*list) {
            let mut server = match servers.into_iter().next() {
                Some(Value::Object(x)) => x,
                _ => Default::default(),
            };
            if let Some(Value::Array(users)) = server.remove("users") {
                if let Some(Value::Object(u)) = users.into_iter().next() {
                    server.extend(u);
                }
            }
            // what was already written flat stays
            for (k, v) in server {
                s.entry(k).or_insert(v);
            }
        }
    }
    let Some(mux) = o.as_object_mut().and_then(|x| x.remove("mux")) else {
        return;
    };
    if *list != "vnext" || mux["enabled"] != true {
        return;
    }
    // (-1 = that kind is not shared; nothing written = Xray's own 8)
    let n = |k: &str, none: i64| mux[k].as_i64().unwrap_or(none).max(0);
    let mut m = json!({ "maxInnerConns": n("concurrency", 8), "xudpMaxInnerConns": n("xudpConcurrency", 0) });
    if let Some(x) = mux["xudpProxyUDP443"].as_str().filter(|x| !x.is_empty()) {
        m["xudpProxyUDP443"] = json!(x);
    }
    o["settings"]["multiplex"] = m;
}

/// The reverse of `flat` for an app that still reads its server from the older form
pub fn nested(o: &mut Value) {
    let protocol = o["protocol"].as_str().unwrap_or("").to_string();
    let Some((_, list)) = NESTED.iter().find(|x| x.0.contains(&protocol.as_str())) else {
        return;
    };
    let Some(mut s) = o["settings"].as_object().cloned() else {
        return;
    };
    let mut server = json!({ "address": s.remove("address"), "port": s.remove("port") });
    if *list == "vnext" {
        server["users"] = json!([s]);
    } else if let Some(x) = server.as_object_mut() {
        x.extend(s);
    }
    o["settings"] = json!({});
    o["settings"][*list] = json!([server]);
}

/// Local ports of the generated client configs: SOCKS5 (with UDP) and HTTP, on 127.0.0.1 only
pub(super) const CLIENT_SOCKS_PORT: u16 = 10808;
pub(super) const CLIENT_HTTP_PORT: u16 = 10809;

/// A complete Xray client config for one share link (what Xray-core, v2rayNG or V2Box import as a JSON
/// profile): local SOCKS and HTTP proxies, the link's outbound, direct and block, private addresses
/// direct; DNS from the panel's DNS setting. Built from the link itself, so it always dials what the
/// link dials (the CDN address when the inbound has one).
pub fn client_config(app: &App, name: &str, link: &str) -> Result<Value, String> {
    let mut proxy = link_outbound(link)?;
    proxy["tag"] = json!("proxy");
    // a fragment link (3.65): the proxy dials through a freedom outbound that splits the TLS ClientHello
    let frag = link_fragment(link).map(|(p, l, i)| json!({ "tag": "fragment", "protocol": "freedom", "settings": { "fragment": { "packets": p, "length": l, "interval": i } } }));
    if frag.is_some() {
        if !proxy["streamSettings"].is_object() {
            proxy["streamSettings"] = json!({});
        }
        proxy["streamSettings"]["sockopt"] = json!({ "dialerProxy": "fragment" });
    }
    let dns: Vec<String> = app
        .db
        .get("dns")
        .split(',')
        .map(|x| x.trim().to_string())
        .filter(|x| x.parse::<std::net::IpAddr>().is_ok())
        .collect();
    let mut c = json!({
        "remarks": name,
        "log": { "loglevel": "warning" },
        "inbounds": [
            { "tag": "socks", "listen": "127.0.0.1", "port": CLIENT_SOCKS_PORT, "protocol": "socks",
              "settings": { "auth": "noauth", "udp": true },
              "sniffing": { "enabled": true, "destOverride": ["http", "tls", "quic"] } },
            { "tag": "http", "listen": "127.0.0.1", "port": CLIENT_HTTP_PORT, "protocol": "http", "settings": {} },
        ],
        "outbounds": [proxy, { "tag": "direct", "protocol": "freedom" }, { "tag": "block", "protocol": "blackhole" }],
        "routing": { "domainStrategy": "AsIs", "rules": [{ "type": "field", "ip": ["geoip:private"], "outboundTag": "direct" }] },
    });
    if !dns.is_empty() {
        c["dns"] = json!({ "servers": dns });
    }
    if let (Some(f), Some(o)) = (frag, c["outbounds"].as_array_mut()) {
        o.push(f);
    }
    Ok(c)
}
