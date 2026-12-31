//! The port book: every port in use on every server of the panel and by whom, from everything the panel knows: the
//! VPN cores (running, or planned for a server that is being installed), the Xray inbounds, the tunnels, the panel
//! itself, and what each server's agent sees listening right now. A new core, inbound or tunnel gets a port nothing
//! uses on any server, so a tunnel can bring every server's ports to one entry and nothing ever clashes. A port in
//! use is never moved from here.
use crate::api::err;
use crate::guard;
use crate::App;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

pub fn router() -> Router<Arc<App>> {
    Router::new().route("/api/ports", get(list))
}

/// One port held on one server
#[derive(Clone, Debug, PartialEq)]
pub struct Hold {
    /// panel server id ("local", an agent server's id, or "node:<id>" for a VPN node without an agent)
    pub server: String,
    pub port: u16,
    pub udp: bool,
    pub kind: Kind,
    /// the core, the inbound's or the tunnel's id, or the program's systemd unit
    pub id: String,
    /// what an error or the page calls it
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// a VPN core that runs there
    Core,
    /// a port kept for a core that is being installed
    Planned,
    Xray,
    Tunnel,
    Panel,
    /// any other program listening there now
    Program,
}

/// Ports nothing new ever gets: SSH, DNS, the web, and the ports a CDN passes (an inbound may want them)
const WELL_KNOWN: &[u16] = &[
    22, 53, 80, 443, 853, 2053, 2083, 2087, 2096, 7443, 8080, 8880,
];
/// Where a port is looked for, by what it is for
const RANGES: &[(&str, &[(u16, u16)])] = &[
    ("wg", &[(51820, 51999), (52000, 52999)]),
    ("awg", &[(51820, 51999), (52000, 52999)]),
    ("hy2", &[(8443, 8499), (30000, 30999)]),
    ("xray", &[(8443, 8499), (10000, 10999)]),
    ("tunnel", &[(20000, 21999)]),
];

/// Everything the panel knows to hold a port now
pub fn book(app: &App) -> Vec<Hold> {
    let list = crate::agents::servers(app);
    let server_of = |nid: &str| {
        if nid == "local" {
            return "local".to_string();
        }
        list.iter()
            .find(|s| s.node == nid)
            .map(|s| s.id.clone())
            .unwrap_or_else(|| format!("node:{}", nid))
    };
    let mut v: Vec<Hold> = vec![];
    for u in crate::servers::all_uses(app) {
        v.push(Hold {
            server: server_of(&u.node),
            port: u.port,
            udp: true,
            kind: Kind::Core,
            id: u.proto.into(),
            name: crate::access::core_name(u.proto).into(),
        });
    }
    let planned = |v: &mut Vec<Hold>, server: &str, ports: &[u16]| {
        for (proto, port) in crate::servers::PROTOS.iter().zip(ports) {
            // a core that runs already says its port itself
            let runs = v
                .iter()
                .any(|h| h.server == server && h.kind == Kind::Core && h.id == *proto);
            if *port > 0 && !runs {
                v.push(Hold {
                    server: server.into(),
                    port: *port,
                    udp: true,
                    kind: Kind::Planned,
                    id: proto.to_string(),
                    name: crate::access::core_name(proto).into(),
                });
            }
        }
    };
    for n in app.db.nodes() {
        let ports: Vec<u16> =
            serde_json::from_str(&app.db.get(&format!("core_ports_{}", n.id))).unwrap_or_default();
        planned(&mut v, &server_of(&n.id), &ports);
    }
    for s in list.iter().filter(|s| s.node.is_empty()) {
        planned(&mut v, &s.id, &s.ports);
    }
    for ib in crate::xray::panel::settings(app).inbounds {
        let (tcp, udp) = crate::xray::panel::ib_sockets(&ib);
        for u in [(false, tcp), (true, udp)]
            .into_iter()
            .filter(|x| x.1)
            .map(|x| x.0)
        {
            v.push(Hold {
                server: ib.server.clone(),
                port: ib.port,
                udp: u,
                kind: Kind::Xray,
                id: ib.id.clone(),
                name: if ib.remark.is_empty() {
                    "Xray".into()
                } else {
                    format!("Xray ({})", ib.remark)
                },
            });
        }
    }
    for t in crate::tunnelapi::tunnels() {
        for (server, port, udp) in t.needs.iter().cloned() {
            v.push(Hold {
                server,
                port,
                udp,
                kind: Kind::Tunnel,
                id: t.id.clone(),
                name: t.name.clone(),
            });
        }
    }
    if let Some(p) = app
        .env
        .get("HTTPS_PORT")
        .and_then(|p| p.trim().parse().ok())
    {
        v.push(Hold {
            server: "local".into(),
            port: p,
            udp: false,
            kind: Kind::Panel,
            id: "panel".into(),
            name: crate::agents::local_name(app),
        });
    }
    let known: HashSet<(String, u16, bool)> = v
        .iter()
        .map(|h| (h.server.clone(), h.port, h.udp))
        .collect();
    for server in std::iter::once("local".to_string()).chain(list.iter().map(|s| s.id.clone())) {
        for (port, udp, prog, unit) in crate::agents::listening_on(&server).unwrap_or_default() {
            if !known.contains(&(server.clone(), port, udp)) {
                v.push(Hold {
                    server: server.clone(),
                    port,
                    udp,
                    kind: Kind::Program,
                    name: crate::agents::holder_name(&prog, &unit),
                    id: unit,
                });
            }
        }
    }
    v
}

/// The port numbers a new core, inbound or tunnel must not get: every held one, on whatever server and of either
/// protocol, both ends of what the tunnels carry, and the well-known ones
pub fn numbers(holds: &[Hold]) -> HashSet<u16> {
    let mut t: HashSet<u16> = WELL_KNOWN.iter().copied().collect();
    t.extend(holds.iter().map(|h| h.port));
    for tu in crate::tunnelapi::tunnels() {
        for (a, b) in tu.carries.tcp.iter().chain(tu.carries.udp.iter()) {
            t.insert(*a);
            t.insert(*b);
        }
    }
    t
}

/// The first free port of the range of `what` ("wg", "awg", "hy2", "xray", "tunnel"), taken from then on; 0 when
/// the range is full
pub fn pick(taken: &mut HashSet<u16>, what: &str) -> u16 {
    RANGES
        .iter()
        .find(|(k, _)| *k == what)
        .into_iter()
        .flat_map(|(_, r)| r.iter())
        .find_map(|(a, b)| (*a..=*b).find(|p| !taken.contains(p)))
        .inspect(|p| {
            taken.insert(*p);
        })
        .unwrap_or(0)
}

/// A port nothing uses on any server, for `what`
pub fn free(app: &App, what: &str) -> Result<u16, String> {
    match pick(&mut numbers(&book(app)), what) {
        0 => Err("no free port is left in this range".into()),
        p => Ok(p),
    }
}

/// Who holds `port` on `server`, but for the holds `own` says are the asker's
pub fn holder<'a>(
    holds: &'a [Hold],
    server: &str,
    port: u16,
    udp: bool,
    own: impl Fn(&Hold) -> bool,
) -> Option<&'a Hold> {
    holds
        .iter()
        .find(|h| h.server == server && h.port == port && h.udp == udp && !own(h))
}

/// The refusal for a port that is taken
pub fn refusal(h: &Hold) -> String {
    format!(
        "{} port {} is already used by {}",
        if h.udp { "UDP" } else { "TCP" },
        h.port,
        h.name
    )
}

/// The entry ports of a tunnel's list: "443", "8443:443", "4000-4010" (what is not a port is the controller's to
/// refuse)
fn entry_ports(list: &Value) -> Vec<u16> {
    let mut v = vec![];
    for item in list.as_array().into_iter().flatten() {
        let s = item.as_str().unwrap_or("");
        let a = s.split(':').next().unwrap_or("").trim();
        match a.split_once('-') {
            Some((x, y)) => {
                if let (Ok(x), Ok(y)) = (x.trim().parse::<u16>(), y.trim().parse::<u16>()) {
                    v.extend(x..=y.min(x.saturating_add(511)));
                }
            }
            None => v.extend(a.parse::<u16>()),
        }
    }
    v
}

/// Whether a link of this protocol listens on UDP (FakeTCP's packets are TCP on the wire)
pub(crate) fn link_udp(transport: &str) -> bool {
    matches!(transport, "kcp" | "hq" | "game")
}

/// The sockets a tunnel takes: (panel server id, port, udp); `b` = the tunnel as the panel's form sends it
fn tunnel_needs(b: &Value) -> Vec<(String, u16, bool)> {
    let s = |k: &str| b[k].as_str().unwrap_or("").to_string();
    let n = |v: &Value| v.as_u64().and_then(|p| u16::try_from(p).ok()).unwrap_or(0);
    let entry = s("entry");
    let side = if s("mode") == "direct" {
        s("exit")
    } else {
        entry.clone()
    };
    let link_udp = link_udp(&s("transport"));
    let mut v = vec![];
    let mut on_entry = |tcp: &Value, udp: &Value| {
        v.extend(
            entry_ports(tcp)
                .into_iter()
                .map(|p| (entry.clone(), p, false)),
        );
        v.extend(
            entry_ports(udp)
                .into_iter()
                .map(|p| (entry.clone(), p, true)),
        );
    };
    match s("kind").as_str() {
        "awg" => {
            let a = &b["awg"];
            on_entry(&a["fwd_tcp"], &a["fwd_udp"]);
            // the interface binds its port on both ends, whichever dials, also with a link beside it
            v.push((entry.clone(), n(&a["port"]), true));
            v.push((s("exit"), n(&a["port"]), true));
            if a["wrap"] == true {
                v.push((side, n(&b["port"]), link_udp));
                v.push((entry.clone(), n(&a["wrap_port"]), true));
            }
        }
        "fwd" => on_entry(&b["tcp"], &b["udp"]),
        _ => {
            on_entry(&b["tcp"], &b["udp"]);
            v.push((side, n(&b["port"]), link_udp));
        }
    }
    v.retain(|x| x.1 > 0);
    v
}

/// Whether a tunnel can take its ports: none of them may belong to a core, an inbound, the panel or another program
/// on that server (a kernel tunnel would silently take a core's users with it). Tunnels among themselves are the
/// controller's to check. `id`: the tunnel being changed, whose own sockets are not in its way.
pub fn tunnel_fits(app: &App, b: &Value, id: Option<&str>) -> Result<(), String> {
    let holds = book(app);
    let mut old: Vec<(String, u16, bool)> = vec![];
    for t in crate::tunnelapi::tunnels() {
        if Some(t.id.as_str()) == id {
            // (a controller before 4.3.5 names an AmneziaWG port on one end only)
            old.extend(tunnel_needs(&json!(t)));
            old.extend(t.needs);
        }
    }
    for (server, port, udp) in tunnel_needs(b) {
        // what it had already is not judged again: switching a tunnel off and on never fails on it
        if old
            .iter()
            .any(|(s, p, u)| *s == server && *p == port && *u == udp)
        {
            continue;
        }
        let own = |h: &Hold| h.kind == Kind::Tunnel || h.id == "kanki-tunnel-agent.service";
        if let Some(h) = holder(&holds, &server, port, udp, own) {
            return Err(refusal(h));
        }
    }
    Ok(())
}

/// GET /api/ports: every held port by server, and a free one for each thing the panel can add
async fn list(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    let a = app.clone();
    // the panel's own listeners are read from /proc
    let holds = match tokio::task::spawn_blocking(move || book(&a)).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("ports: {}", e);
            return err(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            );
        }
    };
    let mut taken = numbers(&holds);
    let mut free = serde_json::Map::new();
    for (what, _) in RANGES {
        free.insert(what.to_string(), json!(pick(&mut taken, what)));
    }
    let used: Vec<Value> = holds
        .iter()
        .map(|h| {
            json!({ "server": h.server, "port": h.port, "udp": h.udp, "kind": h.kind, "id": h.id, "name": h.name })
        })
        .collect();
    Json(json!({ "used": used, "free": free })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hold(server: &str, port: u16, udp: bool, kind: Kind, id: &str) -> Hold {
        Hold {
            server: server.into(),
            port,
            udp,
            kind,
            id: id.into(),
            name: id.into(),
        }
    }

    #[test]
    fn a_new_port_is_free_on_every_server_and_never_given_twice() {
        let mut t = numbers(&[
            hold("local", 51820, true, Kind::Core, "wg"),
            hold("a", 51821, true, Kind::Planned, "wg"),
            hold("b", 51822, true, Kind::Tunnel, "t1"),
            hold("b", 51823, false, Kind::Program, "x"),
            hold("a", 8443, false, Kind::Xray, "i1"),
        ]);
        assert_eq!(pick(&mut t, "wg"), 51824);
        assert_eq!(pick(&mut t, "awg"), 51825);
        assert_eq!(pick(&mut t, "hy2"), 8444);
        assert_eq!(pick(&mut t, "xray"), 8445);
        assert_eq!(pick(&mut t, "tunnel"), 20000);
        assert_eq!(pick(&mut t, "nothing"), 0);
        // the second range once the first is full
        t.extend(51820..=51999);
        assert_eq!(pick(&mut t, "wg"), 52000);
    }

    /// Cores running and planned, inbounds and tunnels of the whole panel are in the book
    #[test]
    fn the_book_knows_cores_plans_inbounds_and_tunnels() {
        let app = crate::test_app();
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,info,online) VALUES('n1','DE','https://de.example.com:2096','de.example.com','t','{\"wg_pub\":\"k\",\"wg_port\":51820}',1)", &[]).unwrap();
        app.db.set("core_ports_n1", "[51830,51831,8450]");
        crate::agents::save_servers(
            &app,
            &[
                crate::agents::TServer {
                    id: "de".into(),
                    node: "n1".into(),
                    ..Default::default()
                },
                crate::agents::TServer {
                    id: "new".into(),
                    ports: vec![51840, 51841, 8460],
                    ..Default::default()
                },
            ],
        );
        crate::tunnelapi::test_set(vec![crate::tunnelapi::Tunnel {
            id: "t1".into(),
            enabled: true,
            needs: vec![("de".into(), 20000, true)],
            carries: crate::tunnelapi::Carries {
                tcp: vec![],
                udp: vec![(51850, 51820)],
            },
            ..Default::default()
        }]);
        let b = book(&app);
        let has = |server: &str, port: u16, kind: Kind| {
            b.iter()
                .any(|h| h.server == server && h.port == port && h.udp && h.kind == kind)
        };
        assert!(has("de", 51820, Kind::Core));
        // the running WireGuard says its own port: the plan for it is no second one
        assert!(!has("de", 51830, Kind::Planned));
        assert!(has("de", 51831, Kind::Planned) && has("de", 8450, Kind::Planned));
        assert!(has("new", 51840, Kind::Planned) && has("new", 8460, Kind::Planned));
        assert!(has("de", 20000, Kind::Tunnel));
        let n = numbers(&b);
        for p in [51820, 51831, 51840, 51841, 51850, 8450, 8460, 20000] {
            assert!(n.contains(&p), "{}", p);
        }
    }

    /// A tunnel is refused the port of a core or an inbound on its server, and keeps its own when it is changed
    #[test]
    fn a_tunnel_never_takes_a_core_s_port() {
        let app = crate::test_app();
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,info,online) VALUES('n1','DE','https://de.example.com:2096','de.example.com','t','{\"wg_pub\":\"k\",\"wg_port\":51820,\"hy2_port\":8443}',1)", &[]).unwrap();
        crate::agents::save_servers(
            &app,
            &[crate::agents::TServer {
                id: "de".into(),
                node: "n1".into(),
                ..Default::default()
            }],
        );
        let link = |entry: &str, exit: &str, mode: &str, port: u16, udp: &str| json!({ "kind": "link", "entry": entry, "exit": exit, "mode": mode, "transport": "hq", "port": port, "tcp": [], "udp": [udp] });
        // Iran brings Germany's WireGuard port to itself: fine, that port is free on the Iran server
        assert!(tunnel_fits(&app, &link("ir", "de", "reverse", 20000, "51820"), None).is_ok());
        // Germany as the entry already has WireGuard there
        let e = tunnel_fits(&app, &link("de", "ir", "reverse", 20000, "51820"), None).unwrap_err();
        assert!(e.contains("51820") && e.contains("WireGuard"), "{}", e);
        // the exit listens in direct mode: its own port may not be the Hysteria2 one
        assert!(tunnel_fits(&app, &link("ir", "de", "direct", 8443, "51820"), None).is_err());
        assert!(tunnel_fits(&app, &link("ir", "de", "direct", 20000, "4000-4010"), None).is_ok());
        // a kernel forward too, and an AmneziaWG link's own port
        let nat = json!({ "kind": "fwd", "entry": "de", "exit": "ir", "mode": "reverse", "fwd": { "mode": "nat" }, "udp": ["51700-51900"] });
        assert!(tunnel_fits(&app, &nat, None).is_err());
        let awg = json!({ "kind": "awg", "entry": "ir", "exit": "de", "mode": "direct", "awg": { "port": 51820 } });
        assert!(tunnel_fits(&app, &awg, None).is_err());
        // its interface binds the port on both ends, whichever dials, and also with a link beside it
        for (entry, exit, mode) in [("ir", "de", "reverse"), ("de", "ir", "direct")] {
            for wrap in [false, true] {
                let mut t = json!({ "kind": "awg", "entry": entry, "exit": exit, "mode": mode, "transport": "wss",
                    "port": 20000, "awg": { "port": 51820, "wrap": wrap, "wrap_port": 41001 } });
                let e = tunnel_fits(&app, &t, None).unwrap_err();
                assert!(e.contains("51820") && e.contains("WireGuard"), "{}", e);
                t["awg"]["port"] = json!(51900);
                assert!(tunnel_fits(&app, &t, None).is_ok());
            }
        }
        // one made before that was known: switched off and on, it is not refused what it has (its controller says less)
        crate::tunnelapi::test_set(vec![crate::tunnelapi::Tunnel {
            id: "old".into(),
            kind: "awg".into(),
            entry: "ir".into(),
            exit: "de".into(),
            mode: "reverse".into(),
            awg: Some(json!({ "port": 51820 })),
            needs: vec![("ir".into(), 51820, true)],
            ..Default::default()
        }]);
        let same = json!({ "kind": "awg", "entry": "ir", "exit": "de", "mode": "reverse", "awg": { "port": 51820 } });
        assert!(tunnel_fits(&app, &same, Some("old")).is_ok());
        assert!(tunnel_fits(&app, &same, None).is_err());
    }

    #[test]
    fn the_ports_of_a_tunnel_are_read_as_the_controller_reads_them() {
        assert_eq!(
            entry_ports(&json!(["443", "8443:443", "4000-4002", "x", ""])),
            vec![443, 8443, 4000, 4001, 4002]
        );
        let n = tunnel_needs(
            &json!({ "kind": "awg", "entry": "a", "exit": "b", "mode": "reverse", "transport": "wss", "port": 2053,
            "awg": { "port": 51900, "wrap": true, "wrap_port": 41001, "fwd_udp": ["51820"] } }),
        );
        assert_eq!(
            n,
            vec![
                ("a".to_string(), 51820, true),
                ("a".to_string(), 51900, true),
                ("b".to_string(), 51900, true),
                ("a".to_string(), 2053, false),
                ("a".to_string(), 41001, true)
            ]
        );
    }
}
