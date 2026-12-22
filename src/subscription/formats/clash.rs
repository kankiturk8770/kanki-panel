//! The account as a config of mihomo (Clash.Meta) and the apps built on it: Clash Verge, FlClash, ClashMetaForAndroid …
use super::{Entry, Kind, WgConf, TEST_URL};
use crate::xray::panel::Link;
use serde_json::{json, Map, Value};

const MAIN: &str = "KANKI";
const AUTO: &str = "Auto";

/// The name mihomo has for an option of XHTTP: `scMaxEachPostBytes` → `sc-max-each-post-bytes`
fn kebab(k: &str) -> String {
    match k {
        "noGRPCHeader" => return "no-grpc-header".into(),
        "uplinkHTTPMethod" => return "uplink-http-method".into(),
        "xmux" => return "reuse-settings".into(),
        _ => {}
    }
    let mut s = String::new();
    for c in k.replace("sessionID", "session").chars() {
        if c.is_ascii_uppercase() {
            s.push('-');
        }
        s.push(c.to_ascii_lowercase());
    }
    s
}

/// XHTTP's shared options (a link's `extra`): the ones that are text stay text
fn xhttp_extra(extra: &str) -> Option<Map<String, Value>> {
    if extra.is_empty() {
        return Some(Map::new());
    }
    let v: Map<String, Value> = serde_json::from_str(extra).ok()?;
    let plain = |v: Value| match v {
        Value::Number(n) => json!(n.to_string()),
        v => v,
    };
    Some(
        v.into_iter()
            .map(|(k, v)| match v {
                Value::Object(m) if k == "xmux" => {
                    let m: Map<String, Value> = m
                        .into_iter()
                        .map(|(k, v)| {
                            let v = if k == "hKeepAlivePeriod" { v } else { plain(v) };
                            (kebab(&k), v)
                        })
                        .collect();
                    (kebab(&k), Value::Object(m))
                }
                v => (kebab(&k), plain(v)),
            })
            .collect(),
    )
}

/// The transport of a link: false = mihomo has none like it for this protocol
fn transport(l: &Link, v: &mut Value) -> bool {
    let path = match l.get("path") {
        "" => "/",
        p => p,
    };
    match l.get("type") {
        "" | "tcp" | "raw" if l.get("headerType") == "http" => {
            if l.scheme == "trojan" {
                return false;
            }
            v["network"] = json!("http");
            v["http-opts"] = json!({ "method": "GET", "path": [path] });
            if !l.get("host").is_empty() {
                v["http-opts"]["headers"] = json!({ "Host": crate::util::csv(l.get("host")) });
            }
        }
        "" | "tcp" | "raw" => v["network"] = json!("tcp"),
        n @ ("ws" | "httpupgrade") => {
            v["network"] = json!("ws");
            v["ws-opts"] = json!({ "path": path });
            if !l.get("host").is_empty() {
                v["ws-opts"]["headers"] = json!({ "Host": l.get("host") });
            }
            if n == "httpupgrade" {
                v["ws-opts"]["v2ray-http-upgrade"] = json!(true);
            }
        }
        "grpc" => {
            v["network"] = json!("grpc");
            v["grpc-opts"] = json!({ "grpc-service-name": l.get("serviceName") });
        }
        "xhttp" if l.scheme == "vless" => {
            let Some(mut o) = xhttp_extra(l.get("extra")) else {
                return false;
            };
            o.insert("path".into(), json!(path));
            for (k, x) in [("host", l.get("host")), ("mode", l.get("mode"))] {
                if !x.is_empty() && x != "auto" {
                    o.insert(k.into(), json!(x));
                }
            }
            v["network"] = json!("xhttp");
            v["xhttp-opts"] = Value::Object(o);
        }
        _ => return false,
    }
    true
}

/// A link as a proxy of mihomo (None = it cannot: mKCP, masks, Trojan without TLS)
fn proxy(name: &str, l: &Link) -> Option<Value> {
    let mut v = json!({ "name": name, "server": l.host, "port": l.port });
    match l.scheme.as_str() {
        "hysteria2" => {
            v["type"] = json!("hysteria2");
            v["password"] = json!(l.cred);
            for (k, of) in [
                ("sni", "sni"),
                ("obfs", "obfs"),
                ("obfs-password", "obfs-password"),
                ("ports", "mport"),
                ("fingerprint", "pinSHA256"),
            ] {
                if !l.get(of).is_empty() {
                    v[k] = json!(l.get(of));
                }
            }
            if l.get("insecure") == "1" && l.get("pinSHA256").is_empty() {
                v["skip-cert-verify"] = json!(true);
            }
            return Some(v);
        }
        "ss" => {
            let (method, pass) = l.cred.split_once(':')?;
            v["type"] = json!("ss");
            v["cipher"] = json!(method);
            v["password"] = json!(pass);
            v["udp"] = json!(true);
            return Some(v);
        }
        "vless" => {
            v["type"] = json!("vless");
            v["uuid"] = json!(l.cred);
            for k in ["flow", "encryption"] {
                if !["", "none"].contains(&l.get(k)) {
                    v[k] = json!(l.get(k));
                }
            }
        }
        "vmess" => {
            v["type"] = json!("vmess");
            v["uuid"] = json!(l.cred);
            v["alterId"] = json!(0);
            v["cipher"] = json!("auto");
        }
        "trojan" => {
            v["type"] = json!("trojan");
            v["password"] = json!(l.cred);
        }
        _ => return None,
    }
    v["udp"] = json!(true);
    if !l.get("fm").is_empty() || !transport(l, &mut v) {
        return None;
    }
    let sni = if l.scheme == "trojan" {
        "sni"
    } else {
        "servername"
    };
    match l.get("security") {
        s @ ("tls" | "reality") => {
            if l.scheme != "trojan" {
                v["tls"] = json!(true);
            }
            if !l.get("sni").is_empty() {
                v[sni] = json!(l.get("sni"));
            }
            v["client-fingerprint"] = json!(match l.get("fp") {
                // (of an app's own browsers only Chrome surely has the key REALITY asks for)
                _ if s == "reality" => "chrome",
                "" => "chrome",
                "randomized" => "random",
                x => x,
            });
            if !l.get("alpn").is_empty() {
                v["alpn"] = json!(crate::util::csv(l.get("alpn")));
            }
            if s == "reality" {
                v["reality-opts"] = json!({
                    "public-key": l.get("pbk"),
                    "short-id": l.get("sid"),
                    // mihomo leaves this key out of its greeting unless told, and Xray's REALITY turns such a client away
                    "support-x25519mlkem768": true,
                });
            } else if !l.get("ech").is_empty() {
                v["ech-opts"] = json!({ "enable": true, "config": l.get("ech") });
            }
        }
        _ if l.scheme == "trojan" => return None,
        _ => {}
    }
    Some(v)
}

/// A WireGuard or AmneziaWG config as a proxy of mihomo
fn tunnel(name: &str, c: &WgConf) -> Option<Value> {
    let (host, port) = c.place()?;
    let mut v = json!({
        "name": name, "type": "wireguard", "server": host, "port": port, "ip": c.ip,
        "private-key": c.key, "public-key": c.peer, "pre-shared-key": c.psk,
        "allowed-ips": ["0.0.0.0/0", "::/0"], "udp": true, "mtu": c.mtu, "persistent-keepalive": c.keepalive,
    });
    if c.awg {
        let set: crate::awgconf::Set = c.params.iter().cloned().collect();
        let mut o = json!({ "version": crate::awgconf::generation(&set).max(2) });
        for (k, x) in &c.params {
            let key = if k.len() == 2 || k.starts_with("Jm") {
                k.to_ascii_lowercase()
            } else {
                kebab(k).trim_start_matches('-').to_string()
            };
            o[key] = match (k.as_bytes().first(), x.as_str()) {
                (_, "on") => json!(true),
                (_, "off") => json!(false),
                // (the headers may be ranges: text)
                (Some(b'J' | b'S'), n) => n.parse::<u32>().map_or(json!(n), |n| json!(n)),
                (_, x) => json!(x),
            };
        }
        v["amnezia-wg-option"] = o;
    }
    Some(v)
}

/// The whole config. `off` = why the account gives none now ("" = it does)
pub fn config(entries: &[Entry], off: &str) -> String {
    let proxies: Vec<Value> = entries
        .iter()
        .filter_map(|e| match &e.kind {
            Kind::Link(l) => proxy(&e.name, l),
            Kind::Wg(c) => tunnel(&e.name, c),
        })
        .collect();
    let names: Vec<&Value> = proxies.iter().map(|p| &p["name"]).collect();
    let groups = if names.is_empty() {
        // a config without a way out still loads, and says why
        json!([{ "name": if off.is_empty() { MAIN } else { off }, "type": "select", "proxies": ["REJECT"] }])
    } else {
        let mut all = vec![json!(AUTO)];
        all.extend(names.iter().map(|n| (*n).clone()));
        all.push(json!("DIRECT"));
        json!([
            { "name": MAIN, "type": "select", "proxies": all },
            { "name": AUTO, "type": "url-test", "proxies": names, "url": TEST_URL, "interval": 300, "tolerance": 50 },
        ])
    };
    let way = groups[0]["name"].as_str().unwrap_or(MAIN).to_string();
    let mut rules: Vec<String> = super::HOME_NETS
        .iter()
        .map(|n| {
            let kind = if n.contains(':') {
                "IP-CIDR6"
            } else {
                "IP-CIDR"
            };
            format!("{},{},DIRECT,no-resolve", kind, n)
        })
        .collect();
    // sites in Iran are opened from there (no lists: a list that cannot be fetched stops the app)
    rules.push("DOMAIN-SUFFIX,ir,DIRECT".into());
    rules.push(format!("MATCH,{}", way));
    let c = json!({
        "mixed-port": 7890,
        "allow-lan": false,
        "mode": "rule",
        "log-level": "warning",
        "ipv6": false,
        "unified-delay": true,
        "profile": { "store-selected": true },
        "dns": {
            "enable": true, "ipv6": false, "enhanced-mode": "fake-ip", "fake-ip-range": "198.18.0.1/16",
            "fake-ip-filter": ["*.lan", "*.local", "+.ir"],
            "default-nameserver": ["1.1.1.1", "8.8.8.8"],
            "nameserver": ["https://1.1.1.1/dns-query", "https://8.8.8.8/dns-query"],
            "proxy-server-nameserver": ["https://1.1.1.1/dns-query", "https://8.8.8.8/dns-query", "1.1.1.1", "8.8.8.8"],
            "respect-rules": true,
        },
        "proxies": proxies,
        "proxy-groups": groups,
        "rules": rules,
    });
    let mut out = String::new();
    write(&c, 0, &mut out);
    out
}

/// The order of a map's first keys; the others follow by name
const FIRST: &[&str] = &[
    "name",
    "type",
    "server",
    "port",
    "mixed-port",
    "allow-lan",
    "mode",
    "log-level",
    "ipv6",
    "unified-delay",
    "profile",
    "dns",
    "proxies",
    "proxy-groups",
    "rules",
];

/// YAML in blocks; every text in JSON's quotes, which YAML reads the same way
fn write(v: &Value, depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth);
    match v {
        Value::Object(m) if !m.is_empty() => {
            let mut keys: Vec<&String> = m.keys().collect();
            let at = |k: &str| FIRST.iter().position(|f| *f == k).unwrap_or(FIRST.len());
            keys.sort_by(|a, b| at(a).cmp(&at(b)).then(a.cmp(b)));
            for k in keys {
                out.push_str(&pad);
                out.push_str(k);
                out.push(':');
                nested(&m[k], depth + 1, out);
            }
        }
        Value::Array(a) if !a.is_empty() => {
            for x in a {
                out.push_str(&pad);
                out.push('-');
                if x.is_object() || x.is_array() {
                    // the first line of the item goes on the dash's
                    let mut item = String::new();
                    write(x, depth + 1, &mut item);
                    out.push(' ');
                    out.push_str(item.trim_start());
                } else {
                    nested(x, depth + 1, out);
                }
            }
        }
        v => {
            out.push_str(&pad);
            out.push_str(&v.to_string());
            out.push('\n');
        }
    }
}

fn nested(v: &Value, depth: usize, out: &mut String) {
    let block = matches!(v, Value::Object(m) if !m.is_empty())
        || matches!(v, Value::Array(a) if !a.is_empty());
    if block {
        out.push('\n');
        write(v, depth, out);
    } else {
        out.push(' ');
        out.push_str(&v.to_string());
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_by_mihomos_names() {
        for (a, b) in [
            ("scMaxEachPostBytes", "sc-max-each-post-bytes"),
            ("xPaddingObfsMode", "x-padding-obfs-mode"),
            ("sessionIDPlacement", "session-placement"),
            ("noGRPCHeader", "no-grpc-header"),
            ("HeaderProtectionKey", "-header-protection-key"),
        ] {
            assert_eq!(kebab(a), b);
        }
        let m = xhttp_extra(
            r#"{"xPaddingBytes":"50-90","scMaxEachPostBytes":9,"xmux":{"maxConcurrency":16,"hKeepAlivePeriod":5}}"#,
        )
        .unwrap();
        assert_eq!(
            Value::Object(m),
            json!({ "x-padding-bytes": "50-90", "sc-max-each-post-bytes": "9", "reuse-settings": { "max-concurrency": "16", "h-keep-alive-period": 5 } })
        );
    }

    #[test]
    fn yaml_in_blocks() {
        let mut s = String::new();
        write(
            &json!({ "b": [], "name": "a: \"b\" # c\n", "l": [{ "type": "x", "name": 1, "o": { "k": true } }, "t", [1]], "z": {} }),
            0,
            &mut s,
        );
        assert_eq!(
            s,
            "name: \"a: \\\"b\\\" # c\\n\"\nb: []\nl:\n  - name: 1\n    type: \"x\"\n    o:\n      k: true\n  - \"t\"\n  - - 1\nz: {}\n"
        );
    }
}
