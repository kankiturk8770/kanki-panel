//! The panel's reading of the controller's state: ports followed back through tunnels, the alerts, and the checks
//! on what is passed to the controller. Every test works on its own `Snapshot` (the shared copy is never touched).
use super::*;
use serde_json::json;
use std::collections::HashSet;

fn tun(id: &str, entry: &str, exit: &str, tcp: &[(u16, u16)], udp: &[(u16, u16)]) -> Tunnel {
    Tunnel {
        id: id.into(),
        name: format!("T-{}", id),
        entry: entry.into(),
        exit: exit.into(),
        kind: "link".into(),
        transport: "tcp".into(),
        enabled: true,
        carries: Carries {
            tcp: tcp.to_vec(),
            udp: udp.to_vec(),
        },
        ..Default::default()
    }
}

fn snap(tunnels: Vec<Tunnel>) -> Snapshot {
    Snapshot {
        tunnels,
        at: 1,
        ..Default::default()
    }
}

/// The panel has a server `id`
fn server(app: &crate::App, id: &str) {
    let mut v = crate::agents::servers(app);
    v.push(crate::agents::TServer {
        id: id.into(),
        name: id.to_uppercase(),
        ..Default::default()
    });
    crate::agents::save_servers(app, &v);
}

#[test]
fn the_panel_and_the_controller_name_the_panel_server_apart() {
    assert_eq!(agent_id("local"), PANEL_AGENT);
    assert_eq!(server_id(PANEL_AGENT), "local");
    assert_eq!(agent_id("tabc1234"), "tabc1234");
    assert_eq!(server_id(&agent_id("tabc1234")), "tabc1234");
}

#[test]
fn a_port_is_followed_back_to_the_first_iran_server() {
    // Iran (ir) 9443 → Turkey (tr) 8443 → Germany (de) 443; UDP 51820 straight from ir to de
    let s = snap(vec![
        tun("a", "tr", "de", &[(8443, 443)], &[]),
        tun("b", "ir", "tr", &[(9443, 8443)], &[]),
        tun("c", "ir", "de", &[], &[(51820, 51820)]),
    ]);
    assert_eq!(
        port_entry_in(&s, "de", 443, true),
        Some(("ir".into(), 9443))
    );
    assert_eq!(
        port_entry_in(&s, "de", 51820, false),
        Some(("ir".into(), 51820))
    );
    // TCP and UDP are apart, and a port no tunnel carries has no entry
    assert_eq!(port_entry_in(&s, "de", 51820, true), None);
    assert_eq!(port_entry_in(&s, "de", 80, true), None);
    assert_eq!(first_entry_in(&s, "de"), "ir");
    assert_eq!(first_entry_in(&s, "ir"), "");
    assert_eq!(carried_to_in(&s, "de", 51820, false), Some("T-c".into()));
    assert_eq!(carried_to_in(&s, "de", 51821, false), None);
}

#[test]
fn the_narrowest_tunnel_on_the_way_of_a_port_is_found() {
    let way = |s: &Snapshot, port: u16| narrowest_in(s, "de", port, false);
    let awg = |mut t: Tunnel, v: Value| {
        t.kind = "awg".into();
        t.awg = Some(v);
        t
    };
    // Iran → Turkey over an AmneziaWG link, Turkey → Germany over a Kanki link (no limit of its own)
    let mut s = snap(vec![
        tun("a", "tr", "de", &[], &[(4001, 51820)]),
        awg(
            tun("b", "ir", "tr", &[], &[(4000, 4001)]),
            json!({ "mtu": 0, "wrap": false }),
        ),
        tun("c", "ir", "de", &[], &[(8443, 8443)]),
    ]);
    assert_eq!(way(&s, 51820), Some((AWG_MTU, "T-b".into())));
    assert_eq!(way(&s, 8443), None);
    // a second way to the same port, through a link inside a Kanki link: the config must fit that one too
    s.tunnels.push(awg(
        tun("d", "ir2", "de", &[], &[(4000, 51820)]),
        json!({ "mtu": 0, "wrap": true }),
    ));
    assert_eq!(way(&s, 51820), Some((AWG_WRAPPED_MTU, "T-d".into())));
    // what the admin set counts, and before it what the interfaces really have
    s.tunnels[3].awg = Some(json!({ "mtu": 1440, "wrap": true }));
    assert_eq!(way(&s, 51820), Some((AWG_MTU, "T-b".into())));
    let route = |id: &str, entry: Value, exit: Value| Route {
        id: id.into(),
        entry_status: entry,
        exit_status: exit,
        ..Default::default()
    };
    s.routes = vec![
        route("b", json!({ "mtu": 1400 }), Value::Null),
        // a GRE link over a route of 1420, seen by one end so far; the other end is an older agent
        route("c", json!({ "mtu": 1396 }), json!({ "links": 1 })),
    ];
    assert_eq!(way(&s, 51820), Some((1400, "T-b".into())));
    assert_eq!(way(&s, 8443), Some((1396, "T-c".into())));
    // a tunnel that is off carries nobody, and tunnels in a ring end
    s.tunnels[2].enabled = false;
    assert_eq!(way(&s, 8443), None);
    s.tunnels.push(tun("e", "de", "ir", &[], &[(51820, 4000)]));
    assert_eq!(way(&s, 51820), Some((1400, "T-b".into())));
}

#[test]
fn a_loop_of_tunnels_ends_and_a_disabled_one_carries_nothing() {
    let mut off = tun("x", "ir", "de", &[(443, 443)], &[]);
    off.enabled = false;
    let s = snap(vec![
        tun("a", "de", "tr", &[(443, 443)], &[]),
        tun("b", "tr", "de", &[(443, 443)], &[]),
        off,
    ]);
    // de ← tr ← de: stops at tr instead of walking forever
    assert_eq!(port_entry_in(&s, "de", 443, true), Some(("tr".into(), 443)));
    assert!(!s.tunnels.iter().any(|t| t.enabled && t.entry == "ir"));
}

#[test]
fn the_address_asked_for_picks_its_own_route_or_none() {
    let s = snap(vec![
        tun("a", "ir1", "de", &[(2001, 443)], &[]),
        tun("b", "ir2", "de", &[(2002, 443)], &[]),
    ]);
    let ir2 = |e: &str| e == "ir2";
    assert_eq!(
        port_entry_at_in(&s, "de", 443, true, true, &ir2),
        Some(("ir2".into(), 2002))
    );
    // an Iran server that carries nothing here: no config through it, not some other server's route
    let ir3 = |e: &str| e == "ir3";
    assert_eq!(port_entry_at_in(&s, "de", 443, true, true, &ir3), None);
    // no address asked for: any route
    let none = |_: &str| false;
    assert!(port_entry_at_in(&s, "de", 443, true, false, &none).is_some());
}

/// A server deleted while its agent stayed at the controller was reported offline every day, for ever
#[test]
fn the_agent_of_a_deleted_server_is_no_alert_and_only_an_unused_one_is_a_stray_to_remove() {
    let app = crate::test_app();
    server(&app, "ir");
    let now = 1_000_000;
    let agent = |id: &str, reference: &str, seen_at: i64| Agent {
        id: id.into(),
        reference: reference.into(),
        enrolled: true,
        seen_at,
        ..Default::default()
    };
    let mut s = snap(vec![tun("a", "ir", "used", &[(443, 443)], &[])]);
    s.agents = vec![
        agent("ir", "ir", now - 5),
        agent(PANEL_AGENT, "local", now - 5),
        agent("old", "old", now - 40 * 86_400),
        agent("used", "used", now - 40 * 86_400),
        // added at the controller by hand: not the panel's to judge
        agent("hand", "", now - 40 * 86_400),
    ];
    let h = health_in(&app, &s, &HashSet::new(), now);
    let mut keys: Vec<&str> = h.iter().map(|x| x.0.as_str()).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["ts:ir", "ts:panel"]);
    let known = known_servers(&app);
    let found: Vec<(&str, usize)> = strays(&s, &known)
        .into_iter()
        .map(|(a, on)| (a.id.as_str(), on.len()))
        .collect();
    assert_eq!(found, [("old", 0), ("used", 1)]);
}

#[test]
fn alerts_judge_a_tunnel_only_while_both_ends_report() {
    let app = crate::test_app();
    server(&app, "ir");
    let now = 10_000;
    let agent = |id: &str, seen_at: i64| Agent {
        id: id.into(),
        enrolled: true,
        seen_at,
        ..Default::default()
    };
    let mut s = snap(vec![tun("a", "ir", "local", &[(443, 443)], &[])]);
    s.agents = vec![agent("ir", now - 5), agent(PANEL_AGENT, now - 5)];
    s.routes = vec![Route {
        id: "a".into(),
        up: false,
        ..Default::default()
    }];
    let off = HashSet::new();
    let h = health_in(&app, &s, &off, now);
    let key = |k: &str| h.iter().find(|x| x.0 == k).map(|x| x.2);
    assert_eq!(key("ts:ir"), Some(true));
    assert_eq!(key("tu:a"), Some(false));
    // the Iran agent went quiet: it is the alert, the tunnel is not judged
    s.agents[0].seen_at = now - ONLINE_SECS - 1;
    let h = health_in(&app, &s, &off, now);
    assert!(h.iter().any(|x| x.0 == "ts:ir" && !x.2));
    assert!(!h.iter().any(|x| x.0 == "tu:a"));
    // up, slow and lossy: the ping and the path alerts
    s.agents[0].seen_at = now;
    s.routes[0].up = true;
    s.routes[0].judged = Judged {
        window: Some(Window {
            n: 10,
            loss: 6.0,
            ping: TUNNEL_SLOW_MS + 1,
            jit: 40.0,
            max: 2000,
        }),
        bad: Some(true),
    };
    let h = health_in(&app, &s, &off, now);
    let key = |k: &str| h.iter().find(|x| x.0 == k).map(|x| x.2);
    assert_eq!(key("tu:a"), Some(true));
    assert_eq!(key("tp:a"), Some(false));
    assert_eq!(key("pq:a"), Some(false));
    // nothing read from the controller yet: no alert at all
    assert!(health_in(&app, &Snapshot::default(), &off, now).is_empty());
}

#[test]
fn the_controller_settings_are_checked_before_they_are_kept() {
    use client::{clean_pin, ApiCfg};
    let pin = "ab".repeat(32);
    let good = ApiCfg {
        url: "https://10.0.0.1:7443".into(),
        key: "k".repeat(40),
        pin: pin.clone(),
    };
    assert!(good.check().is_ok());
    // empty: tunnels are off, which is valid
    assert!(ApiCfg::default().check().is_ok());
    for (url, key, p) in [
        ("http://10.0.0.1:7443", "k".repeat(40), pin.clone()),
        ("https://10.0.0.1:7443/x", "k".repeat(40), pin.clone()),
        ("https://user@10.0.0.1:7443", "k".repeat(40), pin.clone()),
        ("https://10.0.0.1", "k".repeat(40), pin.clone()),
        ("https://10.0.0.1:7443", "short".into(), pin.clone()),
        (
            "https://10.0.0.1:7443",
            format!("{}\n", "k".repeat(40)),
            pin.clone(),
        ),
        ("https://10.0.0.1:7443", "k".repeat(40), "zz".repeat(32)),
        ("https://10.0.0.1:7443", "k".repeat(40), "ab".repeat(31)),
    ] {
        let c = ApiCfg {
            url: url.into(),
            key,
            pin: p,
        };
        assert!(c.check().is_err(), "{} accepted", c.url);
    }
    // a pin copied with colons and capitals is the same pin
    let colons = pin
        .to_uppercase()
        .as_bytes()
        .chunks(2)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(":");
    assert_eq!(clean_pin(&colons), Ok(pin));
}

/// Every change of a tunnel is called by what changed, not «a tunnel was changed»
#[test]
fn a_changed_tunnel_says_what_changed() {
    use super::changes::change_of;
    let old = Tunnel {
        port: 443,
        conns: 4,
        ..tun("a", "ir", "se", &[], &[])
    };
    let why = |new: &Tunnel| change_of(Some(&old), Some(new)).map(|v| v["why"].clone());
    assert_eq!(why(&old.clone()), None, "a save that changes nothing");
    let port = Tunnel {
        port: 2053,
        ..old.clone()
    };
    let v = change_of(Some(&old), Some(&port)).unwrap();
    assert_eq!(
        v,
        json!({ "name": "T-a", "why": ["port"], "from": 443, "to": 2053 })
    );
    let off = Tunnel {
        enabled: false,
        ..old.clone()
    };
    assert_eq!(why(&off), Some(json!(["off"])));
    let many = Tunnel {
        exit: "nl".into(),
        transport: "wss".into(),
        tcp: vec!["8443".into()],
        sni: "example.test".into(),
        ..old.clone()
    };
    assert_eq!(
        why(&many),
        Some(json!(["ends", "transport", "carries", "config"]))
    );
    // an AmneziaWG tunnel: its port and what it carries are in its own part
    let awg = |port: u16, tcp: &str, mtu: u16| Tunnel {
        kind: "awg".into(),
        awg: Some(json!({ "port": port, "fwd_tcp": [tcp], "mtu": mtu })),
        ..tun("a", "ir", "se", &[], &[])
    };
    let was = awg(51820, "443", 1360);
    let why = |new: &Tunnel| change_of(Some(&was), Some(new)).unwrap()["why"].clone();
    assert_eq!(why(&awg(51821, "443", 1360)), json!(["port"]));
    assert_eq!(why(&awg(51820, "8443", 1360)), json!(["carries"]));
    assert_eq!(why(&awg(51820, "443", 1280)), json!(["config"]));
    assert_eq!(change_of(None, Some(&old)).unwrap()["why"], json!(["new"]));
    assert_eq!(
        change_of(Some(&old), None).unwrap()["why"],
        json!(["deleted"])
    );
    assert_eq!(change_of(None, None), None);
}

/// The note is kept on both servers of the tunnel, the one it left too
#[test]
fn a_changed_tunnel_is_noted_on_every_server_it_had() {
    let app = crate::test_app();
    let before = snap(vec![tun("a", "ir", "se", &[], &[])]);
    test_set(vec![tun("a", "ir", "nl", &[], &[])]);
    changes::note(&app, &before, "a", false);
    changes::note(&app, &before, "other", false);
    let kept: Vec<(String, String)> = app
        .db
        .immediate(|c| {
            let mut q = c
                .prepare("SELECT sid, args FROM events WHERE kind='action' ORDER BY sid")
                .map_err(|e| e.to_string())?;
            let rows = q
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
        })
        .unwrap();
    let sids: Vec<&str> = kept.iter().map(|k| k.0.as_str()).collect();
    assert_eq!(sids, ["ir", "nl", "se"]);
    let a: serde_json::Value = serde_json::from_str(&kept[0].1).unwrap();
    assert_eq!(
        a,
        json!({ "what": "tunnel", "name": "T-a", "why": ["ends"] })
    );
}
