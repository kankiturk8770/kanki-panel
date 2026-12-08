//! A server's tunnel configs.
//!
//! Users get, next to the direct configs (the server's own address), a second copy of every config through
//! Iran: WireGuard, AmneziaWG, Hysteria2 and Xray. The copies are the server's second entry in the
//! subscription (`<id>@tunnel`), so every app, old or new, lists them as a server of their own. Plain
//! WireGuard is given only this way: straight to a server abroad it does not pass in Iran.
//!
//! 3.61: nothing is typed any more. The address of each copy is the Iran server of the tunnel that really
//! carries that core's port here (a tunnel, a multi-location route or the forwarded ports of an AmneziaWG
//! link): WireGuard through Iran 2 and Hysteria2 through Iran 3 give Iran 2's and Iran 3's address, and a
//! tunnel moved to another Iran server moves the copy with it at the users' next subscription update. Each
//! port is the one that Iran server really carries to this server (4002 on Iran → 4001 here). A port no
//! tunnel carries gets no copy (it would never connect).
use crate::db::Node;
use crate::App;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

/// setting: Servers page key ("local", the tunnel server id, or "node:<id>") -> Opt
const KEY: &str = "srv_tunnel";

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Opt {
    /// (before 3.61: the tunnel switch; not used any more)
    pub on: bool,
    /// (before 3.61: a typed Iran address; not used any more)
    pub host: String,
    /// the name of these configs in the app ("" = "<server name> (تانل)")
    pub name: String,
    /// (before 3.61: a typed Iran address per core; not used any more)
    pub cores: BTreeMap<String, String>,
}

/// The cores that can have their own Iran address
pub const CORES: [&str; 4] = ["wg", "awg", "hy2", "xray"];

pub fn all(app: &App) -> HashMap<String, Opt> {
    serde_json::from_str(&app.db.get(KEY)).unwrap_or_default()
}

/// 3.61: the typed Iran addresses (server, every core) go once: the tunnels give them now
pub fn drop_retired(app: &App) {
    let _g = edit();
    if app.db.get("twin_auto_v1") == "1" {
        return;
    }
    let mut m = all(app);
    for o in m.values_mut() {
        o.on = false;
        o.host.clear();
        o.cores.clear();
    }
    m.retain(|_, o| *o != Opt::default());
    store(app, &m);
    app.db.set("twin_auto_v1", "1");
}

/// Held across every read-change-write of `srv_tunnel`
fn edit() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

fn store(app: &App, m: &HashMap<String, Opt>) {
    app.db.set(
        KEY,
        &serde_json::to_string(m).unwrap_or_else(|_| "{}".into()),
    );
}

/// { name } from the Servers page, checked: the name of the tunnel configs in the app (the address comes from
/// the tunnels)
pub fn check(b: &Value) -> Result<Opt, String> {
    let name = b["name"].as_str().unwrap_or("").trim().to_string();
    if name.chars().count() > 40 || name.chars().any(|c| c.is_control() || "<>\"".contains(c)) {
        return Err("tunnel name: up to 40 letters, no < > \"".into());
    }
    Ok(Opt {
        name,
        ..Default::default()
    })
}

/// { core, host } from an older page: a core no longer has an address of its own (3.61), so nothing is kept
pub fn check_core(b: &Value) -> Result<(), String> {
    let core = b["core"].as_str().unwrap_or("");
    if !CORES.contains(&core) {
        return Err("unknown core".into());
    }
    Ok(())
}

/// Keeps `o` (checked by `check`) for server `key`
pub fn put_opt(app: &App, key: &str, o: Opt) {
    let _g = edit();
    let mut m = all(app);
    if o == Opt::default() {
        m.remove(key);
    } else {
        m.insert(key.to_string(), o);
    }
    store(app, &m);
}

/// A removed server takes its tunnel setting with it
pub fn forget(app: &App, key: &str) {
    let _g = edit();
    let mut m = all(app);
    if m.remove(key).is_some() {
        store(app, &m);
    }
}

/// A domain or IP: ':' only inside a real IPv6 address (bare or in [ ]), so "host:port" is refused
pub fn valid_host(h: &str) -> bool {
    if h.contains(':') || h.contains('[') || h.contains(']') {
        let ip = h
            .strip_prefix('[')
            .and_then(|x| x.strip_suffix(']'))
            .unwrap_or(h);
        return ip.parse::<std::net::Ipv6Addr>().is_ok();
    }
    if h.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    // a name: labels of 1 to 63 letters, digits and '-', never starting or ending with '-' (no empty label, so
    // no leading, trailing or double dot), and not all digits at the end (a mistyped IPv4 address like 1.2.3)
    let labels: Vec<&str> = h.split('.').collect();
    !h.is_empty()
        && h.len() <= 253
        && labels.iter().all(|l| {
            (1..=63).contains(&l.len())
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
        && !labels
            .last()
            .is_some_and(|l| l.bytes().all(|c| c.is_ascii_digit()))
}

/// The tunnel server id of a VPN node ("local" for the panel server; "" = it has no agent)
pub fn sid_of_node(app: &App, nid: &str) -> String {
    if nid == "local" {
        return "local".into();
    }
    crate::agents::servers(app)
        .into_iter()
        .find(|s| s.node == nid)
        .map(|s| s.id)
        .unwrap_or_default()
}

/// The Servers page key of a VPN node
pub fn key_of_node(app: &App, nid: &str) -> String {
    let sid = sid_of_node(app, nid);
    if sid.is_empty() {
        format!("node:{}", nid)
    } else {
        sid
    }
}

/// A server's tunnel: where its second configs connect
pub struct Twin {
    pub host: String,
    /// the tunnel server id ("" = no agent: ports stay the server's own)
    sid: String,
}

impl Twin {
    /// The port on the Iran address that reaches `port` (TCP or UDP) of this server
    pub fn port(&self, app: &App, port: u16, tcp: bool) -> u16 {
        if self.sid.is_empty() {
            return port;
        }
        crate::agents::port_entry_at(app, &self.sid, port, tcp, &self.host)
            .map(|x| x.1)
            .unwrap_or(port)
    }

    /// The port on the Iran address for `port`, only when the tunnel really brings it here. None = this
    /// server has Kanki tunnels but none carries `port`: a second config on it would never connect (the
    /// app showed ✕), so it is not given at all. A server with no Kanki port tunnel (one set up
    /// elsewhere, or a layer-3 AmneziaWG one) keeps the port as it is.
    pub fn carried(&self, app: &App, port: u16, tcp: bool) -> Option<u16> {
        if self.sid.is_empty() {
            return Some(port);
        }
        match crate::agents::port_entry_at(app, &self.sid, port, tcp, &self.host) {
            Some(x) => Some(x.1),
            None if crate::tunnelapi::has_port_tunnels(&self.sid) => None,
            None => Some(port),
        }
    }

    /// host:port, an IPv6 address in brackets
    pub fn addr(&self, port: u16) -> String {
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]:{}", self.host, port)
        } else {
            format!("{}:{}", self.host, port)
        }
    }
}

/// The tunnel of server `sid` for `port` (TCP or UDP; None = any port): the Iran server whose tunnel really
/// carries it here. None = the server has no panel agent, or no tunnel ends here.
fn make(app: &App, sid: &str, port: Option<u16>, tcp: Option<bool>) -> Option<Twin> {
    if sid.is_empty() {
        return None;
    }
    let host = auto_host(app, sid, port, tcp);
    if host.is_empty() {
        return None;
    }
    Some(Twin {
        host,
        sid: sid.to_string(),
    })
}

/// The Iran address of a server's second configs: the first server of the tunnel that brings `port` here (the
/// asked protocol, else UDP then TCP), else the first server of any tunnel that ends here
pub fn auto_host(app: &App, sid: &str, port: Option<u16>, tcp: Option<bool>) -> String {
    if let Some(p) = port {
        let order: Vec<bool> = match tcp {
            Some(t) => vec![t, !t],
            None => vec![false, true],
        };
        for tcp in order {
            if let Some((entry, _)) = crate::tunnelapi::port_entry(sid, p, tcp) {
                let h = crate::agents::host_of(app, &entry);
                if !h.is_empty() {
                    return h;
                }
            }
        }
    }
    crate::agents::entry_host(app, sid)
}

pub fn default_name(server_name: &str) -> String {
    format!("{} (تانل)", server_name)
}

/// The name a second entry shows in the app: the one set, with the server's name in front when it
/// does not say which server it is (four servers all named «تانل» looked the same in the app)
pub fn named(server_name: &str, set: &str) -> String {
    let set = set.trim();
    if set.is_empty() {
        return default_name(server_name);
    }
    let server = server_name.trim();
    if server.is_empty() || set.to_lowercase().contains(&server.to_lowercase()) {
        set.to_string()
    } else {
        format!("{} · {}", server, set)
    }
}

/// The tunnel of one core of a VPN server: the Iran server that carries its port. None = none, or no tunnel
/// carries this core's port (no second config that would lead nowhere).
pub fn of_node_core(app: &App, n: &Node, core: &str) -> Option<Twin> {
    let port = core_port(n, core);
    let t = make(app, &sid_of_node(app, &n.id), port, Some(false))?;
    match port {
        Some(p) => t.carried(app, p, false).map(|_| t),
        None => Some(t),
    }
}

/// The UDP port of a core on a VPN server (None = not known yet)
pub fn core_port(n: &Node, core: &str) -> Option<u16> {
    let k = match core {
        "wg" => "wg_port",
        "awg" => "awg_port",
        "hy2" => "hy2_port",
        _ => return None,
    };
    let i = crate::api::node_info(n);
    i[k].as_str()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .or_else(|| i[k].as_u64().and_then(|p| u16::try_from(p).ok()))
        .filter(|p| *p > 0)
}

/// The tunnel of an Xray inbound by its server's tunnel server id: the Iran server that carries its port
pub fn of_server(app: &App, sid: &str, port: u16, tcp: bool) -> Option<Twin> {
    make(app, sid, Some(port), Some(tcp))
}

/// The name of a server's second entry in the app: the one set on the Servers page, else «<server> (تانل)».
/// None = no tunnel ends at this server.
pub fn name_of_node(app: &App, n: &Node) -> Option<String> {
    let sid = sid_of_node(app, &n.id);
    if sid.is_empty() || crate::agents::entry_host(app, &sid).is_empty() {
        return None;
    }
    let set = all(app)
        .remove(&key_of_node(app, &n.id))
        .map(|o| o.name)
        .unwrap_or_default();
    Some(named(&n.name, &set))
}

/// For the Servers page: the name set for server `key`, and each VPN port with the Iran server that carries it
/// (found from the tunnels) and the port it gets there
pub fn info(app: &App, key: &str, nid: Option<&str>) -> Value {
    let o = all(app).get(key).cloned().unwrap_or_default();
    let sid = if key.starts_with("node:") {
        String::new()
    } else {
        key.to_string()
    };
    let auto = if sid.is_empty() {
        String::new()
    } else {
        crate::agents::entry_host(app, &sid)
    };
    let mut ports: Vec<Value> = vec![];
    // where the server's own (main) configs point: its own address, or an Iran entry ("tunnel")
    let mut main_via = "direct";
    let row = |proto: String, core: &str, port: u16, tcp: bool| -> Option<Value> {
        let tw = make(app, &sid, Some(port), Some(tcp))?;
        let via = tw.carried(app, port, tcp);
        Some(
            json!({ "proto": proto, "core": core, "host": tw.host, "port": port, "via": via.unwrap_or(port), "tcp": tcp, "carried": via.is_some(), "auto": true }),
        )
    };
    if let Some(n) = nid.and_then(|id| app.db.node(id)) {
        if crate::direct::through_tunnel(app, &n) {
            main_via = "tunnel";
        }
        for c in ["wg", "awg", "hy2"] {
            if let Some(port) = core_port(&n, c) {
                let p = match c {
                    "wg" => "WireGuard",
                    "awg" => "AmneziaWG",
                    _ => "Hysteria2",
                };
                ports.extend(row(p.to_string(), c, port, false));
            }
        }
    }
    if !sid.is_empty() {
        let x = crate::xray::panel::settings(app);
        // an inbound linked through a CDN gets no tunnel copy (`link_tunnel` gives none: its links use the CDN)
        for ib in x.inbounds.iter().filter(|ib| {
            ib.enabled
                && ib.server == sid
                && ib.link_host.trim().is_empty()
                && ib.link_port == 0
                && ib.cdn_address.trim().is_empty()
        }) {
            let name = if ib.remark.is_empty() {
                format!("Xray {}", ib.protocol)
            } else {
                format!("Xray {}", ib.remark)
            };
            ports.extend(row(name, "xray", ib.port, ib.network != "kcp"));
        }
    }
    json!({ "on": !auto.is_empty(), "host": "", "name": o.name, "auto": auto, "uses": auto, "ports": ports, "main_via": main_via, "cores": {} })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_tunnel_name_says_which_server() {
        assert_eq!(super::named("ENGLAND", "تانل"), "ENGLAND · تانل");
        assert_eq!(super::named("Sweden", "Sweden (تانل)"), "Sweden (تانل)");
        assert_eq!(super::named("Sweden", ""), "Sweden (تانل)");
        assert_eq!(super::named("TURKEY", "turkey fast"), "turkey fast");
    }

    use super::*;

    #[test]
    fn addresses_are_checked() {
        assert!(valid_host("ir.example.com"));
        assert!(valid_host("5.5.5.5"));
        assert!(valid_host("[2001:db8::1]"));
        assert!(!valid_host("ir.example.com/x"));
        assert!(!valid_host("a b"));
        assert!(valid_host("2001:db8::1"));
        assert!(!valid_host("ir.example.com:8443"));
        assert!(!valid_host("5.5.5.5:443"));
        assert!(!valid_host("[ir.example.com]"));
        // names are checked label by label
        assert!(!valid_host("-ir.example.com"));
        assert!(!valid_host("ir-.example.com"));
        assert!(!valid_host("ir..example.com"));
        assert!(!valid_host(".ir.example.com"));
        assert!(!valid_host("ir.example.com."));
        assert!(!valid_host(&format!("{}.example.com", "a".repeat(64))));
        assert!(valid_host(&format!("{}.example.com", "a".repeat(63))));
        assert!(!valid_host("ir_x.example.com"));
        assert!(!valid_host(""));
        // a mistyped IPv4 address is no name
        assert!(!valid_host("1.2.3"));
        assert!(!valid_host("1.2.3.256"));
        assert!(valid_host("1.example.com"));
    }

    /// 4.0: a server whose main address already is the Iran entry of its tunnel gets no second entry for the cores
    /// that tunnel carries (they would be listed twice); a core carried through another Iran server keeps its own
    #[test]
    fn no_second_entry_repeats_the_main_one() {
        let app = crate::test_app();
        let info = json!({ "wg_pub": "d2c=", "awg_pub": "YXdn", "wg_port": "51820", "awg_port": "51821", "hy2_port": "8443" });
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,info) VALUES('tr','Turkey','tr.example.com','tr.example.com','t',?1)", &[&info.to_string()]).unwrap();
        let srv = json!([{ "id": "ir2", "name": "Iran 2", "token": "x", "addr": "ir2.example.com" }, { "id": "ir3", "name": "Iran 3", "token": "y", "addr": "ir3.example.com" },
            { "id": "s-tr", "name": "Turkey", "token": "w", "node": "tr" }]);
        app.db.set("tun_servers", &srv.to_string());
        let t = |id: &str, entry: &str, udp: &[(u16, u16)]| crate::tunnelapi::Tunnel {
            id: id.into(),
            name: id.into(),
            entry: entry.into(),
            exit: "s-tr".into(),
            enabled: true,
            carries: crate::tunnelapi::Carries {
                tcp: vec![],
                udp: udp.to_vec(),
            },
            ..Default::default()
        };
        crate::tunnelapi::test_set(vec![
            t("a", "ir2", &[(51820, 51820), (51821, 51821)]),
            t("b", "ir3", &[(8443, 8443)]),
        ]);
        let u = app
            .db
            .create_user("GAMER", 10.0, 30, 1, "wg,awg,hy2", "", "", 0)
            .unwrap();
        // users connect to the server itself: every carried core has its tunnel copy
        let n = app.db.node("tr").unwrap();
        assert_eq!(
            crate::api::twin_protos(&app, &u, &n),
            vec!["wireguard", "amneziawg", "hysteria2"]
        );
        // the main entry points at Iran 2 already: only Hysteria2 (through Iran 3) is a second entry
        app.db
            .exec(
                "UPDATE nodes SET endpoint='IR2.example.com:51820' WHERE id='tr'",
                &[],
            )
            .unwrap();
        let n = app.db.node("tr").unwrap();
        assert!(crate::direct::through_tunnel(&app, &n));
        assert_eq!(crate::api::twin_protos(&app, &u, &n), vec!["hysteria2"]);
        assert_eq!(
            crate::api::host_of_endpoint("[2001:db8::1]:443"),
            "2001:db8::1"
        );
        assert_eq!(crate::api::host_of_endpoint("2001:db8::1"), "2001:db8::1");
    }

    /// 3.61: every core's second config takes the Iran server of the tunnel that carries its own port (the
    /// controller's `carries`: a link's ports or an AmneziaWG link's forwards), never a typed address, and follows
    /// a moved tunnel
    #[test]
    fn each_core_follows_the_tunnel_of_its_port() {
        let app = crate::test_app();
        let info = json!({ "wg_port": "51820", "awg_port": "51821", "hy2_port": "8443" });
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,info) VALUES('tr','Turkey','tr.example.com','tr.example.com','t',?1)", &[&info.to_string()]).unwrap();
        let n = app.db.node("tr").unwrap();
        let srv = json!([{ "id": "ir2", "name": "Iran 2", "token": "x", "addr": "ir2.example.com" }, { "id": "ir3", "name": "Iran 3", "token": "y", "addr": "ir3.example.com" },
            { "id": "ir4", "name": "Iran 4", "token": "z", "addr": "ir4.example.com" }, { "id": "s-tr", "name": "Turkey", "token": "w", "node": "tr" }]);
        app.db.set("tun_servers", &srv.to_string());
        // WireGuard and AmneziaWG through Iran 2; Hysteria2 through Iran 3 (KANKI-UP, 8444 on Iran)
        let t = |id: &str, entry: &str, udp: &[(u16, u16)]| crate::tunnelapi::Tunnel {
            id: id.into(),
            name: id.into(),
            entry: entry.into(),
            exit: "s-tr".into(),
            enabled: true,
            carries: crate::tunnelapi::Carries {
                tcp: vec![],
                udp: udp.to_vec(),
            },
            ..Default::default()
        };
        crate::tunnelapi::test_set(vec![
            t("a", "ir2", &[(51820, 51820), (51821, 51821)]),
            t("b", "ir3", &[(8444, 8443)]),
        ]);
        // an address typed before 3.61 changes nothing
        app.db.set("srv_tunnel", &json!({ "s-tr": { "on": true, "host": "old.example.com", "cores": { "wg": "old.example.com" } } }).to_string());
        let host = |c: &str| of_node_core(&app, &n, c).map(|t| t.host);
        assert_eq!(host("wg").as_deref(), Some("ir2.example.com"));
        assert_eq!(host("awg").as_deref(), Some("ir2.example.com"));
        assert_eq!(host("hy2").as_deref(), Some("ir3.example.com"));
        // the Hysteria2 tunnel moved to Iran 4, as an AmneziaWG link forwarding the port: the address follows
        crate::tunnelapi::test_set(vec![
            t("a", "ir2", &[(51820, 51820), (51821, 51821)]),
            t("c", "ir4", &[(8443, 8443)]),
        ]);
        assert_eq!(host("hy2").as_deref(), Some("ir4.example.com"));
        // the Servers page shows the same, and names the copies
        let v = super::info(&app, "s-tr", Some("tr"));
        let ports = v["ports"].as_array().unwrap();
        assert!(ports
            .iter()
            .any(|p| p["core"] == "wg" && p["host"] == "ir2.example.com"));
        assert!(ports
            .iter()
            .any(|p| p["core"] == "hy2" && p["host"] == "ir4.example.com"));
        // Hysteria2's port is carried by no tunnel now: no second config that would never connect
        crate::tunnelapi::test_set(vec![t("a", "ir2", &[(51820, 51820), (51821, 51821)])]);
        assert!(host("hy2").is_none());
        assert_eq!(host("wg").as_deref(), Some("ir2.example.com"));
        assert_eq!(name_of_node(&app, &n).as_deref(), Some("Turkey (تانل)"));
    }

    #[test]
    fn ipv6_gets_brackets() {
        let t = Twin {
            host: "2001:db8::1".into(),
            sid: String::new(),
        };
        assert_eq!(t.addr(443), "[2001:db8::1]:443");
        let t = Twin {
            host: "ir.example.com".into(),
            sid: String::new(),
        };
        assert_eq!(t.addr(443), "ir.example.com:443");
    }
}
