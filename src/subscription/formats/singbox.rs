//! The account as a config of sing-box, for the version that asks: 1.11 and 1.12 changed what a config looks like, and every
//! version refuses what it does not know.
use super::{Entry, Kind, WgConf, TEST_URL};
use crate::xray::panel::Link;
use serde_json::{json, Value};

/// (major, minor)
pub type Version = (u32, u32);

/// What is taken for an app that does not say
pub const NEWEST: Version = (1, 14);

const MAIN: &str = "KANKI";
const AUTO: &str = "Auto";

/// The version in an app's name: «SFA/1.14.2 (Build 620; sing-box 1.14.2; language fa)»
pub fn version_of(ua: &str) -> Version {
    let l = ua.to_ascii_lowercase();
    let at = ["sing-box ", "sing-box/", "sfa/", "sfi/", "sfm/", "sft/"]
        .iter()
        .find_map(|k| l.split_once(k).map(|x| x.1));
    let mut n = at
        .unwrap_or("")
        .trim_start_matches('v')
        .split(['.', '-', ' ', ';', ')'])
        .map(|x| x.parse::<u32>());
    match (n.next(), n.next()) {
        (Some(Ok(a)), Some(Ok(b))) => (a, b),
        _ => NEWEST,
    }
}

fn tls(l: &Link, v: Version) -> Option<Value> {
    let mut t = json!({ "enabled": true });
    if !l.get("sni").is_empty() {
        t["server_name"] = json!(l.get("sni"));
    }
    if l.scheme == "hysteria2" {
        // (it knows no pin of a certificate, only of a public key)
        if l.get("insecure") == "1" {
            t["insecure"] = json!(true);
        }
        return Some(t);
    }
    if !l.get("alpn").is_empty() {
        t["alpn"] = json!(crate::util::csv(l.get("alpn")));
    }
    let fp = match l.get("fp") {
        // (of an app's own browsers only Chrome surely has the key REALITY asks for)
        _ if l.get("security") == "reality" => "chrome",
        "" => "chrome",
        x => x,
    };
    match l.get("security") {
        "reality" => {
            t["reality"] =
                json!({ "enabled": true, "public_key": l.get("pbk"), "short_id": l.get("sid") });
        }
        "tls" => {
            if !l.get("ech").is_empty() {
                t["ech"] = json!({ "enabled": true, "config": ["-----BEGIN ECH CONFIGS-----", l.get("ech"), "-----END ECH CONFIGS-----"] });
            }
            if !l.get("fragment").is_empty() && v >= (1, 12) {
                t["fragment"] = json!(true);
            }
        }
        _ => return None,
    }
    t["utls"] = json!({ "enabled": true, "fingerprint": fp });
    Some(t)
}

/// A link as an outbound of sing-box (None = it cannot: XHTTP, mKCP, masks, VLESS' own encryption, Hysteria2's Gecko before
/// 1.14)
fn outbound(name: &str, l: &Link, v: Version) -> Option<Value> {
    let mut o = json!({ "tag": name, "server": l.host, "server_port": l.port });
    match l.scheme.as_str() {
        "hysteria2" => {
            o["type"] = json!("hysteria2");
            o["password"] = json!(l.cred);
            match l.get("obfs") {
                "" => {}
                "gecko" if v < (1, 14) => return None,
                kind => o["obfs"] = json!({ "type": kind, "password": l.get("obfs-password") }),
            }
            if !l.get("mport").is_empty() && v >= (1, 11) {
                let ports: Vec<String> = crate::util::csv(l.get("mport"))
                    .into_iter()
                    .filter(|p| p.contains('-'))
                    .map(|p| p.replace('-', ":"))
                    .collect();
                if !ports.is_empty() {
                    o["server_ports"] = json!(ports);
                }
            }
            o["tls"] = tls(l, v)?;
            return Some(o);
        }
        "ss" => {
            let (method, pass) = l.cred.split_once(':')?;
            o["type"] = json!("shadowsocks");
            o["method"] = json!(method);
            o["password"] = json!(pass);
            return Some(o);
        }
        "vless" => {
            if !["", "none"].contains(&l.get("encryption")) {
                return None;
            }
            o["type"] = json!("vless");
            o["uuid"] = json!(l.cred);
            o["packet_encoding"] = json!("xudp");
            if !l.get("flow").is_empty() {
                o["flow"] = json!(l.get("flow"));
            }
        }
        "vmess" => {
            o["type"] = json!("vmess");
            o["uuid"] = json!(l.cred);
            o["security"] = json!("auto");
        }
        "trojan" => {
            o["type"] = json!("trojan");
            o["password"] = json!(l.cred);
        }
        _ => return None,
    }
    let path = match l.get("path") {
        "" => "/",
        p => p,
    };
    match l.get("type") {
        "" | "tcp" | "raw" if l.get("headerType") != "http" => {}
        "ws" => {
            o["transport"] = json!({ "type": "ws", "path": path });
            if !l.get("host").is_empty() {
                o["transport"]["headers"] = json!({ "Host": l.get("host") });
            }
        }
        "httpupgrade" => {
            o["transport"] = json!({ "type": "httpupgrade", "path": path, "host": l.get("host") })
        }
        "grpc" => o["transport"] = json!({ "type": "grpc", "service_name": l.get("serviceName") }),
        _ => return None,
    }
    if !l.get("fm").is_empty() {
        return None;
    }
    if let Some(t) = tls(l, v) {
        o["tls"] = t;
    }
    Some(o)
}

/// A WireGuard config: an endpoint since 1.11, an outbound before (AmneziaWG it does not know)
fn wireguard(name: &str, c: &WgConf, v: Version) -> Option<Value> {
    if c.awg {
        return None;
    }
    let (host, port) = c.place()?;
    let (own, all) = (format!("{}/32", c.ip), ["0.0.0.0/0", "::/0"]);
    Some(if v >= (1, 11) {
        json!({
            "type": "wireguard", "tag": name, "mtu": c.mtu, "address": [own], "private_key": c.key,
            "peers": [{ "address": host, "port": port, "public_key": c.peer, "pre_shared_key": c.psk, "allowed_ips": all, "persistent_keepalive_interval": c.keepalive }],
        })
    } else {
        json!({
            "type": "wireguard", "tag": name, "mtu": c.mtu, "local_address": [own], "private_key": c.key,
            "server": host, "server_port": port, "peer_public_key": c.peer, "pre_shared_key": c.psk,
        })
    })
}

/// The whole config for version `v`
pub fn config(entries: &[Entry], v: Version) -> Value {
    let (mut outs, mut ends): (Vec<Value>, Vec<Value>) = (vec![], vec![]);
    for e in entries {
        match &e.kind {
            Kind::Link(l) => outs.extend(outbound(&e.name, l, v)),
            Kind::Wg(c) if v >= (1, 11) => ends.extend(wireguard(&e.name, c, v)),
            Kind::Wg(c) => outs.extend(wireguard(&e.name, c, v)),
        }
    }
    let names: Vec<Value> = outs.iter().chain(&ends).map(|o| o["tag"].clone()).collect();
    let none = names.is_empty();
    let mut all: Vec<Value> = vec![];
    if !none {
        let mut pick = vec![json!(AUTO)];
        pick.extend(names.clone());
        all.push(json!({ "type": "selector", "tag": MAIN, "outbounds": pick, "default": AUTO }));
        all.push(json!({ "type": "urltest", "tag": AUTO, "outbounds": names, "url": TEST_URL, "interval": "5m", "tolerance": 50 }));
    }
    all.extend(outs);
    all.push(json!({ "type": "direct", "tag": "direct" }));
    let way = if none { "direct" } else { MAIN };
    // sites in Iran and the home network are opened straight
    let ir = json!([".ir"]);
    let new = v >= (1, 11);
    let mut rules = vec![];
    if new {
        rules.push(json!({ "action": "sniff" }));
        rules.push(json!({ "protocol": "dns", "action": "hijack-dns" }));
    } else {
        all.push(json!({ "type": "dns", "tag": "dns-out" }));
        all.push(json!({ "type": "block", "tag": "block" }));
        rules.push(json!({ "protocol": "dns", "outbound": "dns-out" }));
    }
    rules.push(json!({ "ip_is_private": true, "outbound": "direct" }));
    rules.push(json!({ "domain_suffix": ir, "outbound": "direct" }));
    if none {
        // an account that gives nothing now: nothing goes out beside the VPN either
        rules.push(if new {
            json!({ "network": ["tcp", "udp"], "action": "reject" })
        } else {
            json!({ "network": ["tcp", "udp"], "outbound": "block" })
        });
    }
    let mut route = json!({ "rules": rules, "final": way, "auto_detect_interface": true });
    let mut tun = json!({ "type": "tun", "tag": "tun-in", "address": ["172.19.0.1/30", "fdfe:dcba:9876::1/126"], "auto_route": true, "strict_route": true });
    if !new {
        tun["sniff"] = json!(true);
    }
    let mut remote = if v >= (1, 12) {
        json!({ "type": "https", "tag": "remote", "server": "1.1.1.1" })
    } else {
        json!({ "tag": "remote", "address": "https://1.1.1.1/dns-query" })
    };
    if !none {
        remote["detour"] = json!(MAIN);
    }
    let (local, dns_rules) = if v >= (1, 12) {
        route["default_domain_resolver"] = json!("local");
        (
            json!({ "type": "local", "tag": "local" }),
            json!([{ "domain_suffix": ir, "server": "local" }]),
        )
    } else {
        (
            json!({ "tag": "local", "address": "local", "detour": "direct" }),
            json!([{ "outbound": "any", "server": "local" }, { "domain_suffix": ir, "server": "local" }]),
        )
    };
    let mut c = json!({
        "log": { "level": "warn" },
        "dns": { "servers": [remote, local], "rules": dns_rules, "final": "remote", "strategy": "prefer_ipv4" },
        "inbounds": [tun],
        "outbounds": all,
        "route": route,
        "experimental": { "cache_file": { "enabled": true } },
    });
    if !ends.is_empty() {
        c["endpoints"] = json!(ends);
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_says_its_version() {
        for (ua, v) in [
            (
                "SFA/1.14.2 (Build 620; sing-box 1.14.2; language fa)",
                (1, 14),
            ),
            ("SFI/1.11.4 (Build 2; sing-box 1.11.4)", (1, 11)),
            ("sing-box/1.12.0-beta.3", (1, 12)),
            ("sing-box 1.10.7", (1, 10)),
            ("sing-box", NEWEST),
            ("", NEWEST),
        ] {
            assert_eq!(version_of(ua), v, "{}", ua);
        }
    }
}
