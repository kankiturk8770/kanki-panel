//! Tests of the panel's side of Xray
use super::*;
use crate::db::test_user;

/// 3.85: the server resolves names no domain rule caught, so a domain that points at 127.0.0.1, a private
/// network or an IPv4-mapped IPv6 address meets the block rules; an AsIs saved before counts as IPIfNonMatch
#[test]
fn a_domain_pointing_at_a_private_address_is_checked_by_the_ip_rules() {
    for (set, want) in [
        ("", "IPIfNonMatch"),
        ("AsIs", "IPIfNonMatch"),
        ("IPIfNonMatch", "IPIfNonMatch"),
        ("IPOnDemand", "IPOnDemand"),
    ] {
        let s = XraySettings {
            domain_strategy: set.into(),
            ..Default::default()
        };
        let c = build_config(&s, "local", &[]);
        assert_eq!(c["routing"]["domainStrategy"], want, "{}", set);
        let blocked: Vec<String> = c["routing"]["rules"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["outboundTag"] == "block")
            .flat_map(|r| r["ip"].as_array().cloned().unwrap_or_default())
            .filter_map(|x| x.as_str().map(String::from))
            .collect();
        assert!(
            !blocked.iter().any(|b| b.starts_with("::ffff:")),
            "an IPv4-mapped network blocks every IPv4 address in Xray"
        );
        for net in [
            "127.0.0.0/8",
            "169.254.0.0/16",
            "::/128",
            "64:ff9b::/96",
            "fe80::/10",
        ] {
            assert!(blocked.iter().any(|b| b == net), "{} not blocked", net);
        }
    }
}

/// The reports of a server, at these seconds: (user → bytes, user → address → seconds since it was used)
fn reports(sid: &str, list: &[(i64, Value, Value)]) {
    for (at, users, idle) in list {
        let ips: serde_json::Map<String, Value> = idle
            .as_object()
            .unwrap()
            .iter()
            .map(|(id, m)| {
                let ips: Vec<&String> = m.as_object().unwrap().keys().collect();
                (id.clone(), json!(ips))
            })
            .collect();
        let st = json!({ "run": "r1", "users": users, "online_ips": ips, "online_idle": idle });
        last_status()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(sid.to_string(), (*at, st.clone()));
        note_traffic(sid, &st, *at);
        note_ips(sid, &st, *at);
    }
}

/// A server's devices at `now`: (user, network, seconds since it was used)
fn devices_of(sid: &str, now: i64) -> Vec<(i64, String, i64)> {
    let node = format!("x:{}", sid);
    let mut v: Vec<_> = devices(now)
        .0
        .into_iter()
        .filter(|d| d.node == node)
        .map(|d| (d.user, d.dev, now - d.last))
        .collect();
    v.sort();
    v
}

#[test]
fn a_connection_through_the_iran_tunnel_is_online_and_counted() {
    let sid = "test-tunnel-count";
    let t = now();
    // user 7 connects directly (Xray lists its address); user 9 comes through the tunnel (127.0.0.1: not listed)
    let ip = |idle: i64| json!({ "7": { "5.120.1.1": idle } });
    reports(
        sid,
        &[
            (t - 40, json!({ "7": [0], "9": [0] }), ip(0)),
            (t - 20, json!({ "7": [20_000], "9": [20_000] }), ip(3)),
            (t, json!({ "7": [20_000], "9": [40_000] }), ip(20)),
        ],
    );
    let both = vec![(7, "5.120".to_string(), 20), (9, "?".to_string(), 0)];
    assert_eq!(devices_of(sid, t), both);
    // only a real address can be dropped: the tunnel's connection has none to give
    let addrs: Vec<_> = devices(t)
        .0
        .into_iter()
        .filter(|d| d.node == format!("x:{}", sid))
        .flat_map(|d| d.addrs)
        .collect();
    assert_eq!(addrs, vec!["5.120.1.1".to_string()]);
    // 3.85: the next report is late (15 s round plus a slow deploy): the devices still count until it is
    assert_eq!(devices_of(sid, t + 30).len(), 2);
    // the server says nothing any more: nobody is connected there as far as anyone knows
    assert!(devices_of(sid, t + 70).is_empty());
    ingest(&crate::test_app(), sid, &Value::Null);
}

/// Until 4.2 a phone that left its Wi-Fi was two devices for minutes (Xray lists the old address until its
/// connections time out), and the new network was the one that got closed
#[test]
fn the_old_network_of_a_phone_is_listed_but_quiet() {
    let sid = "test-network-change";
    let t = now();
    let u = |b: i64| json!({ "7": [b] });
    reports(
        sid,
        &[
            (t - 60, u(1000), json!({ "7": { "5.120.1.1": 0 } })),
            (t - 40, u(2000), json!({ "7": { "5.120.1.1": 1 } })),
            (
                t - 20,
                u(3000),
                json!({ "7": { "5.120.1.1": 21, "78.38.4.4": 0 } }),
            ),
            (
                t,
                u(4000),
                json!({ "7": { "5.120.1.1": 41, "78.38.4.4": 2 } }),
            ),
        ],
    );
    assert_eq!(
        devices_of(sid, t),
        vec![(7, "5.120".to_string(), 41), (7, "78.38".to_string(), 2)]
    );
    // one phone behind a carrier's NAT (many addresses of one pool) is one device (3.77.3)
    reports(
        sid,
        &[
            (
                t + 10,
                u(5000),
                json!({ "7": { "78.38.4.4": 9, "78.38.90.1": 0 } }),
            ),
            (
                t + 25,
                u(6000),
                json!({ "7": { "78.38.4.4": 24, "78.38.90.1": 1 } }),
            ),
        ],
    );
    let d = devices_of(sid, t + 25);
    assert_eq!(d.last(), Some(&(7, "78.38".to_string(), 1)));
    // a long download on the only network opens no new connection: the traffic is its own
    reports(
        sid,
        &[
            (t + 70, u(7000), json!({ "7": { "78.38.4.4": 69 } })),
            (t + 85, u(8000), json!({ "7": { "78.38.4.4": 84 } })),
        ],
    );
    assert_eq!(devices_of(sid, t + 85), vec![(7, "78.38".to_string(), 0)]);
    ingest(&crate::test_app(), sid, &Value::Null);
}

/// The live test of 4.3: with one phone held out, the bytes of its tries kept the other one, long gone, «in use»
#[test]
fn a_held_out_phones_tries_are_not_the_other_ones() {
    use crate::places::{Places, Round};
    let sid = "test-held-out";
    let (t, id) = (now(), 880_001i64);
    let user = |b: i64| json!({ id.to_string(): [b] });
    let ip = |v: Value| json!({ id.to_string(): v });
    let mut p = Places::default();
    let judge = |p: &mut Places, at: i64| {
        let (seen, _) = devices(at);
        let seen: Vec<Seen> = seen.into_iter().filter(|d| d.user == id).collect();
        p.round(
            &seen,
            &Round {
                answered: &[format!("x:{}", sid)].into(),
                lists: &Default::default(),
                max: &[(id, 1)].into(),
                now: at,
            },
        )
    };
    for i in 0..5 {
        let at = t + i * 30;
        let both = json!({ "5.120.1.1": 0, "78.38.4.4": 0 });
        reports(sid, &[(at, user(20_000 * (i + 1)), ip(both))]);
        judge(&mut p, at);
    }
    let node = format!("x:{}", sid);
    assert_eq!(
        p.drops_on(&node, "xray"),
        vec![(id, "78.38.4.4".to_string())]
    );
    // the first one leaves; the second keeps trying: bytes, but no address
    let mut open = None;
    for i in 5..12 {
        let at = t + i * 30;
        reports(sid, &[(at, user(20_000 * (i + 1)), json!({}))]);
        if judge(&mut p, at) {
            open = Some(i - 4);
            break;
        }
    }
    assert!(open.is_some_and(|n| n <= 4), "{:?} rounds", open);
    ingest(&crate::test_app(), sid, &Value::Null);
}

/// The app measures every server of its list with one or two small requests, and the connections of a whole batch stay open
/// until the last of it has answered
#[test]
fn an_apps_ping_is_no_device_on_either_way() {
    let sid = "test-ping";
    let t = now();
    let none = || json!({});
    let ip = |idle: i64| json!({ "7": { "5.120.1.1": idle } });
    let u = |direct: u64, tunnel: u64| json!({ "7": [direct], "9": [tunnel] });
    let quiet = |list: &[(i64, Value, Value)]| {
        for one in list {
            reports(sid, std::slice::from_ref(one));
            assert!(devices_of(sid, one.0).is_empty(), "at {}", one.0 - t);
        }
    };
    quiet(&[
        (t, u(0, 0), none()),
        // the first ping: its connection is listed for 12 seconds and does nothing in them
        (t + 5, u(900, 900), ip(1)),
        (t + 10, u(900, 900), ip(6)),
        (t + 17, u(900, 900), ip(13)),
        (t + 20, u(900, 900), none()),
        // once more, seconds later (the tunnel's 15 s after its first), as somebody does who looks for a better server
        (t + 30, u(1800, 1800), ip(0)),
        (t + 35, u(1800, 1800), ip(5)),
        (t + 42, u(1800, 1800), ip(12)),
        (t + 45, u(1800, 1800), none()),
        // … and once more a minute later
        (t + 95, u(2700, 2700), ip(0)),
        (t + 106, u(2700, 2700), ip(11)),
    ]);
    ingest(&crate::test_app(), sid, &Value::Null);
}

/// What the ping of one phone leaves open is not taken for the data of the other one, which uses that server
#[test]
fn a_ping_beside_a_phone_in_use_is_no_second_device() {
    let sid = "test-ping-beside";
    let t = now();
    let u = |b: u64| json!({ "7": [b] });
    let both = |a: i64, b: i64| json!({ "7": { "5.120.1.1": a, "78.38.4.4": b } });
    reports(
        sid,
        &[
            (t, u(0), json!({ "7": { "5.120.1.1": 0 } })),
            (t + 15, u(300_000), json!({ "7": { "5.120.1.1": 1 } })),
            (t + 30, u(600_000), both(0, 1)),
            (t + 45, u(900_000), both(2, 16)),
        ],
    );
    assert_eq!(devices_of(sid, t + 45), vec![(7, "5.120".to_string(), 0)]);
    // the other one connects there too: two devices
    reports(
        sid,
        &[
            (t + 60, u(1_200_000), both(1, 3)),
            (t + 75, u(1_500_000), both(0, 2)),
        ],
    );
    assert_eq!(
        devices_of(sid, t + 75),
        vec![(7, "5.120".to_string(), 0), (7, "78.38".to_string(), 2)]
    );
    // it disconnects, and measures its list from there 40 seconds later: a new connection, not the one it had
    reports(
        sid,
        &[
            (t + 90, u(1_800_000), json!({ "7": { "5.120.1.1": 0 } })),
            (t + 115, u(2_100_000), both(0, 1)),
            (t + 127, u(2_400_000), both(1, 13)),
        ],
    );
    assert_eq!(devices_of(sid, t + 127), vec![(7, "5.120".to_string(), 0)]);
    ingest(&crate::test_app(), sid, &Value::Null);
}

/// Who really is connected is seen, straight and through the tunnel, also when hardly anything moves
#[test]
fn a_quiet_phone_is_still_a_device() {
    let sid = "test-quiet-phone";
    let t = now();
    let u = |direct: u64, tunnel: u64| json!({ "7": [direct], "9": [tunnel] });
    let ip = |idle: i64| json!({ "7": { "5.120.1.1": idle } });
    // a few hundred bytes now and then: seen by the third time
    reports(
        sid,
        &[
            (t, u(0, 0), ip(0)),
            (t + 15, u(300, 300), ip(2)),
            (t + 30, u(600, 600), ip(1)),
        ],
    );
    assert!(devices_of(sid, t + 30).is_empty());
    reports(sid, &[(t + 45, u(900, 900), ip(3))]);
    assert_eq!(
        devices_of(sid, t + 45),
        vec![(7, "5.120".to_string(), 0), (9, "?".to_string(), 0)]
    );
    // nothing for two minutes with its connections open, then one message: the phone that is listed is still the same one
    reports(
        sid,
        &(4..12)
            .map(|i| (t + i * 15, u(900, 900), ip(i * 15 - 42)))
            .collect::<Vec<_>>(),
    );
    reports(sid, &[(t + 180, u(1200, 900), ip(1))]);
    assert_eq!(devices_of(sid, t + 180), vec![(7, "5.120".to_string(), 0)]);
    ingest(&crate::test_app(), sid, &Value::Null);
}

/// A server from before 4.3 does not say when an address was last used: its user is one device, never closed there
#[test]
fn an_older_server_cannot_tell_a_second_device() {
    let sid = "test-older-server";
    let t = now();
    for at in [t - 15, t] {
        let st = json!({ "run": "r1", "users": { "7": [5] }, "online_ips": { "7": ["5.120.1.1", "78.38.4.4"] } });
        last_status()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(sid.to_string(), (at, st.clone()));
        note_ips(sid, &st, at);
    }
    assert_eq!(devices_of(sid, t), vec![(7, String::new(), 0)]);
    ingest(&crate::test_app(), sid, &Value::Null);
}

#[test]
fn uuids_are_stable_and_valid() {
    let a = user_uuid("1234567890");
    assert_eq!(a, user_uuid("1234567890"));
    assert_ne!(a, user_uuid("1234567891"));
    let p: Vec<&str> = a.split('-').collect();
    assert_eq!(
        p.iter().map(|x| x.len()).collect::<Vec<_>>(),
        vec![8, 4, 4, 4, 12]
    );
    assert!(p[2].starts_with('4'));
    assert!("89ab".contains(&p[3][..1]));
}

#[test]
fn reality_keys_match() {
    let (p, q) = reality_keys();
    assert_eq!((p.len(), q.len()), (43, 43));
    let k: [u8; 32] =
        crate::util::b64decode(&format!("{}=", p.replace('-', "+").replace('_', "/")))
            .unwrap()
            .try_into()
            .unwrap();
    let pubk = x25519_dalek::x25519(k, x25519_dalek::X25519_BASEPOINT_BYTES);
    assert_eq!(b64_url(&pubk), q);
}

#[test]
fn links_turn_back_into_outbounds() {
    let u = User {
        id: 3,
        username: "ali".into(),
        code: "99887766".into(),
        enabled: true,
        protocols: "xray".into(),
        ..test_user()
    };
    let (p, q) = reality_keys();
    let ib = Inbound {
        id: "a".into(),
        protocol: "vless".into(),
        port: 443,
        network: "tcp".into(),
        security: "reality".into(),
        flow: "xtls-rprx-vision".into(),
        dest: "www.microsoft.com:443".into(),
        names: "www.microsoft.com".into(),
        private: p,
        public: q.clone(),
        short_ids: "abcd".into(),
        ..Default::default()
    };
    let s = XraySettings::default();
    let l = link_with(&s, &ib, &u, "1.2.3.4").unwrap();
    let o = link_outbound(&l).unwrap();
    assert_eq!(o["protocol"], "vless");
    assert_eq!(o["settings"]["address"], "1.2.3.4");
    assert_eq!(o["settings"]["port"], 443);
    assert_eq!(o["settings"]["id"], crate::creds::xray_uuid(&u));
    assert_eq!(o["settings"]["flow"], "xtls-rprx-vision");
    assert_eq!(o["streamSettings"]["realitySettings"]["publicKey"], q);
    assert_eq!(o["streamSettings"]["realitySettings"]["shortId"], "abcd");
    // Xray's REALITY turns away every greeting without an X25519MLKEM768 key: a browser that sends none is not named
    for (fp, said) in [
        ("", "chrome"),
        ("firefox", "firefox"),
        ("ios", "chrome"),
        ("randomized", "chrome"),
    ] {
        let mut x = ib.clone();
        x.fp = fp.into();
        let l = link_with(&s, &x, &u, "1.2.3.4").unwrap();
        assert!(l.contains(&format!("&fp={}&", said)), "{} {}", fp, l);
    }
    let vm = Inbound {
        id: "b".into(),
        protocol: "vmess".into(),
        port: 8080,
        network: "ws".into(),
        security: "none".into(),
        path: "/x y".into(),
        host: "h.example".into(),
        ..Default::default()
    };
    let o = link_outbound(&link_with(&s, &vm, &u, "5.6.7.8").unwrap()).unwrap();
    assert_eq!(o["settings"]["port"], 8080);
    assert_eq!(o["streamSettings"]["wsSettings"]["path"], "/x y");
    let ss = Inbound {
        id: "c".into(),
        protocol: "shadowsocks".into(),
        port: 9000,
        ss_method: "2022-blake3-aes-128-gcm".into(),
        ss_key: b64_std(&[1u8; 16]),
        ..Default::default()
    };
    let o = link_outbound(&link_with(&s, &ss, &u, "[2001:db8::1]").unwrap()).unwrap();
    assert_eq!(o["settings"]["method"], "2022-blake3-aes-128-gcm");
    assert_eq!(o["settings"]["address"], "2001:db8::1");
    assert!(link_outbound("http://example.com").is_err());
    assert!(link_outbound("vless://11111111-2222-4333-8444-555555555555@1.2.3.4:443?type=tcp&security=reality&pbk=abc#x").is_err());
}

#[test]
fn grpc_vmess_and_odd_links_keep_what_they_say() {
    let u = User {
        id: 4,
        username: "gr".into(),
        code: "11223344".into(),
        enabled: true,
        protocols: "xray".into(),
        ..test_user()
    };
    let s = XraySettings::default();
    // gRPC keeps its multi mode and authority, in VLESS and VMess links alike; VMess keeps its ALPN
    for proto in ["vless", "vmess"] {
        let ib = Inbound {
            id: "g".into(),
            protocol: proto.into(),
            port: 2096,
            network: "grpc".into(),
            security: "tls".into(),
            sni: "g.example.com".into(),
            service: "svc".into(),
            multi_mode: true,
            authority: "auth.example.com".into(),
            alpn: "h2".into(),
            ..Default::default()
        };
        let o = link_outbound(&link_with(&s, &ib, &u, "1.2.3.4").unwrap()).unwrap();
        let g = &o["streamSettings"]["grpcSettings"];
        assert_eq!(
            (
                g["serviceName"].as_str(),
                g["multiMode"].as_bool(),
                g["authority"].as_str()
            ),
            (Some("svc"), Some(true), Some("auth.example.com")),
            "{}",
            proto
        );
        assert_eq!(
            o["streamSettings"]["tlsSettings"]["alpn"],
            json!(["h2"]),
            "{}",
            proto
        );
        assert!(o["streamSettings"]["tcpSettings"].is_null());
    }
    // an '@' in the query is not the end of the user part
    let o =
        link_outbound("trojan://pa%40ss@5.6.7.8:443?type=ws&path=%2Fa%40b&security=tls#n").unwrap();
    assert_eq!(
        (
            o["settings"]["password"].as_str(),
            o["settings"]["address"].as_str()
        ),
        (Some("pa@ss"), Some("5.6.7.8"))
    );
    assert_eq!(o["streamSettings"]["wsSettings"]["path"], "/a@b");
    // the old whole-base64 Shadowsocks form
    let old = format!("ss://{}#x", b64_std(b"aes-128-gcm:pw@9.9.9.9:8388"));
    assert_eq!(link_outbound(&old).unwrap()["settings"]["port"], 8388);
    for bad in [
        "ss://YWVzLTEyOC1nY206cHc@9.9.9.9:8388/?plugin=obfs-local%3Bobfs%3Dhttp",
        "vless://@1.2.3.4:443?type=tcp",
        "vless://id@:443?type=tcp",
        "vless://id@1.2.3.4:0?type=tcp",
        "vless://id@1.2.3.4:443?type=quic",
        "vless://id@1.2.3.4:443?security=xtls",
    ] {
        assert!(link_outbound(bad).is_err(), "{}", bad);
    }
    assert!(link_outbound(&format!("vless://id@1.2.3.4:443?path={}", "a".repeat(9000))).is_err());
}

#[test]
fn the_browser_never_gets_an_outbound_secret_and_saving_keeps_them() {
    let wg = r#"{"protocol":"wireguard","settings":{"secretKey":"S3CRET","peers":[{"publicKey":"PUB"}]}}"#;
    let saved = vec![
        XOut {
            tag: "w".into(),
            kind: "json".into(),
            json: wg.into(),
            ..Default::default()
        },
        XOut {
            tag: "p".into(),
            kind: "socks".into(),
            pass: "pw".into(),
            ..Default::default()
        },
    ];
    let shown: Vec<XOut> = saved.iter().map(masked_out).collect();
    assert!(!shown[0].json.contains("S3CRET") && shown[0].json.contains("PUB"));
    assert_eq!(shown[1].pass, MASK);
    // sent back unchanged: the saved secrets come back
    let back: Vec<XOut> = shown.into_iter().map(|o| unmasked_out(o, &saved)).collect();
    assert_eq!(
        serde_json::from_str::<Value>(&back[0].json).unwrap(),
        serde_json::from_str::<Value>(wg).unwrap()
    );
    assert_eq!(back[1].pass, "pw");
    // a mask under another tag never picks up someone else's secret
    let other = unmasked_out(
        XOut {
            tag: "new".into(),
            pass: MASK.into(),
            ..Default::default()
        },
        &saved,
    );
    assert_eq!(other.pass, MASK);
    // a new value is kept
    let typed = unmasked_out(
        XOut {
            tag: "p".into(),
            pass: "new-pw".into(),
            ..Default::default()
        },
        &saved,
    );
    assert_eq!(typed.pass, "new-pw");
    let raw = format!("[{}]", wg);
    assert_eq!(
        unmasked_text(&masked_text(&raw), &raw),
        serde_json::from_str::<Value>(&raw).unwrap().to_string()
    );
}

#[test]
fn link_values_are_only_what_xray_knows() {
    let ok = Inbound {
        protocol: "vless".into(),
        network: "xhttp".into(),
        fp: "chrome".into(),
        mode: "stream-up".into(),
        short_ids: "ab,0123456789abcdef".into(),
        ..Default::default()
    };
    assert!(check_link_values(&ok).is_ok());
    for bad in [
        Inbound {
            fp: "chrome&pbk=x".into(),
            ..ok.clone()
        },
        Inbound {
            mode: "auto&x=1".into(),
            ..ok.clone()
        },
        Inbound {
            flow: "xtls-rprx-direct".into(),
            ..ok.clone()
        },
        Inbound {
            short_ids: "abc".into(),
            ..ok.clone()
        },
        Inbound {
            short_ids: "0123456789abcdef01".into(),
            ..ok.clone()
        },
        Inbound {
            short_ids: "zz".into(),
            ..ok.clone()
        },
    ] {
        assert!(
            check_link_values(&bad).is_err(),
            "{:?}",
            (bad.fp, bad.mode, bad.flow, bad.short_ids)
        );
    }
}

#[test]
fn a_user_the_server_stops_reporting_is_forgotten() {
    let st = |users: Value| json!({ "run": "r1", "users": users });
    note_traffic("nt1", &st(json!({ "-41": [100], "-42": [100] })), 1000);
    note_traffic("nt1", &st(json!({ "-41": [200], "-42": [100] })), 1010);
    // -42 never moved and is no longer reported; -41 moved and stays a while
    note_traffic("nt1", &st(json!({ "-41": [200] })), 1020);
    let has = |id: i64| {
        seen()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&("nt1".to_string(), id))
    };
    assert!(has(-41) && !has(-42));
    note_traffic("nt1", &st(json!({})), 1010 + 600);
    assert!(!has(-41));
}

#[test]
fn shadowsocks_is_plain_tcp_and_udp_and_kcp_is_udp() {
    let ss = Inbound {
        protocol: "shadowsocks".into(),
        network: "tcp".into(),
        ..Default::default()
    };
    assert_eq!(ib_sockets(&ss), (true, true));
    assert_eq!(
        ib_sockets(&Inbound {
            protocol: "vless".into(),
            network: "kcp".into(),
            ..Default::default()
        }),
        (false, true)
    );
    assert_eq!(
        ib_sockets(&Inbound {
            protocol: "vless".into(),
            network: "ws".into(),
            ..Default::default()
        }),
        (true, false)
    );
}

#[test]
fn settings_changed_at_once_are_all_kept() {
    let app = crate::test_app();
    let hs: Vec<_> = (0..8)
        .map(|i| {
            let a = app.clone();
            std::thread::spawn(move || {
                let (_cfg, mut s) = edit(&a);
                s.servers.push(XServer {
                    server: format!("s{}", i),
                    ..Default::default()
                });
                save(&a, &s);
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    let s = settings(&app);
    assert_eq!(s.servers.len(), 8);
    // one secret, made once
    assert_eq!(s.secret.len(), 40);
    assert_eq!(settings(&app).secret, s.secret);
}

#[test]
fn limits_stop_an_inbound() {
    let mut ib = Inbound {
        total_gb: 1.0,
        ..Default::default()
    };
    assert_eq!(ib_state(&ib, 0), "");
    assert_eq!(ib_state(&ib, 2 * 1024 * 1024 * 1024), "depleted");
    ib.total_gb = 0.0;
    ib.expire = 1;
    assert_eq!(ib_state(&ib, 0), "expired");
}

#[test]
fn automatic_certificates_use_the_domain() {
    let u = User {
        id: 3,
        username: "ali".into(),
        code: "99887766".into(),
        enabled: true,
        protocols: "xray".into(),
        ..test_user()
    };
    let ib = Inbound {
        id: "a".into(),
        protocol: "trojan".into(),
        port: 443,
        network: "tcp".into(),
        security: "tls".into(),
        sni: "de.example.com".into(),
        acme: true,
        ..Default::default()
    };
    let l = link_with(&XraySettings::default(), &ib, &u, "1.2.3.4").unwrap();
    assert!(l.contains("@de.example.com:443?"), "{}", l);
    assert!(l.contains("sni=de.example.com"));
}

#[test]
fn rules_only_point_at_known_outbounds() {
    let tags = vec!["direct".to_string(), "block".to_string(), "de".to_string()];
    let r = XRule {
        domain: "geosite:openai, domain:example.com".into(),
        users: vec![4],
        outbound: "de".into(),
        ..Default::default()
    };
    let v = rule_json(&r, &tags, &[]).unwrap();
    assert_eq!(v["domain"], json!(["geosite:openai", "domain:example.com"]));
    assert_eq!(v["user"], json!(["u4"]));
    assert!(rule_json(
        &XRule {
            outbound: "nope".into(),
            ..r.clone()
        },
        &tags,
        &[]
    )
    .is_none());
    assert!(rule_json(
        &XRule {
            outbound: "de".into(),
            ..Default::default()
        },
        &tags,
        &[]
    )
    .is_none());
}

#[test]
fn a_deleted_user_leaves_the_inbounds_limited_to_it() {
    let app = crate::test_app();
    let a = app
        .db
        .create_user("AAA", 0.0, 30, 1, "xray", "", "", 0)
        .unwrap();
    let b = app
        .db
        .create_user("BBB", 0.0, 30, 1, "xray", "", "", 0)
        .unwrap();
    save(
        &app,
        &XraySettings {
            inbounds: vec![
                Inbound {
                    id: "only-a".into(),
                    only: vec![a.id],
                    ..Default::default()
                },
                Inbound {
                    id: "a-and-b".into(),
                    only: vec![a.id, b.id],
                    ..Default::default()
                },
            ],
            ..Default::default()
        },
    );
    crate::api::delete_user(&app, a.id).unwrap();
    // a later user gets the same number, and must not get A's inbound
    app.db.set("freed_numbers", "");
    let c = app
        .db
        .create_user("CCC", 0.0, 30, 1, "xray", "", "", 0)
        .unwrap();
    assert_eq!(c.id, a.id);
    let s = settings(&app);
    assert_eq!(s.inbounds[0].only, vec![0]); // still nobody, not "everyone"
    assert_eq!(s.inbounds[1].only, vec![b.id]);
}

#[test]
fn a_server_with_a_tunnel_gets_a_copy_of_each_link_through_iran() {
    let app = crate::test_app();
    let (p, q) = reality_keys();
    let mut x = XraySettings {
        on: true,
        servers: vec![XServer {
            server: "de".into(),
            address: "de.example.com".into(),
            ssl: false,
            ..Default::default()
        }],
        inbounds: vec![
            Inbound {
                id: "t".into(),
                server: "de".into(),
                enabled: true,
                protocol: "trojan".into(),
                port: 2083,
                network: "tcp".into(),
                security: "tls".into(),
                remark: "tr".into(),
                ..Default::default()
            },
            Inbound {
                id: "r".into(),
                server: "de".into(),
                enabled: true,
                protocol: "vless".into(),
                port: 443,
                network: "tcp".into(),
                security: "reality".into(),
                dest: "www.microsoft.com:443".into(),
                names: "www.microsoft.com".into(),
                private: p,
                public: q,
                short_ids: "abcd".into(),
                ..Default::default()
            },
            // a CDN link keeps its own address: no copy
            Inbound {
                id: "c".into(),
                server: "de".into(),
                enabled: true,
                protocol: "vless".into(),
                port: 8080,
                network: "ws".into(),
                security: "none".into(),
                link_host: "cdn.example.com".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    app.db.set("xray_cfg", &serde_json::to_string(&x).unwrap());
    // Iran → Germany: TCP 443 on Iran is 2083 here, 8443 on Iran is 443 here
    let t = crate::tunnelapi::Tunnel {
        id: "a".into(),
        entry: "ir".into(),
        exit: "de".into(),
        tcp: vec!["443:2083".into(), "8443:443".into()],
        enabled: true,
        carries: crate::tunnelapi::Carries {
            tcp: vec![(443, 2083), (8443, 443)],
            udp: vec![],
        },
        ..Default::default()
    };
    crate::tunnelapi::test_set(vec![t.clone()]);
    // the Iran servers: their address is the copies' address, nothing typed anywhere (3.61)
    let ir = crate::agents::TServer {
        id: "ir".into(),
        name: "Iran".into(),
        addr: "ir.example.com".into(),
        ..Default::default()
    };
    let ir2 = crate::agents::TServer {
        id: "ir2".into(),
        name: "Iran-2".into(),
        addr: "ir2.example.com".into(),
        ..Default::default()
    };
    crate::agents::save_servers(&app, &[ir, ir2]);
    let u = User {
        id: 3,
        username: "ali".into(),
        code: "99887766".into(),
        enabled: true,
        protocols: "xray".into(),
        ..test_user()
    };
    let confs = || crate::api::v2_confs(&app, &u);
    let l = confs();
    let names: Vec<&str> = l.iter().map(|x| x.name.as_str()).collect();
    // the straight ones first, then the tunnel's, numbered on (the server's name while its country is not known yet)
    assert_eq!(
        names,
        vec![
            "de · 1",
            "de · 2",
            "de · 3",
            "de · 4 (🇮🇷 Tunnel)",
            "de · 5 (🇮🇷 Tunnel)"
        ],
        "{:?}",
        l
    );
    // with its country known: its flag and the country
    app.db.set("exit_geo", &json!({ "xray:de": { "ip": "1.2.3.4", "cc": "DE", "city": "Frankfurt", "ts": crate::util::now() } }).to_string());
    let l2 = confs();
    assert_eq!(l2[0].name, "🇩🇪 Germany · 1");
    assert_eq!(l2[3].name, "🇩🇪 Germany · 4 (🇮🇷 Tunnel)");
    for c in &l2 {
        assert_eq!(read_link(&c.link).unwrap().name, c.name);
    }
    let link = |i: usize| l[i].link.as_str();
    assert!(link(0).contains("@de.example.com:2083?"), "{}", link(0));
    assert!(link(2).contains("@cdn.example.com:"), "{}", link(2));
    // through Iran on the port the tunnel carries; TLS keeps the server's own name
    assert!(link(3).contains("@ir.example.com:443?"), "{}", link(3));
    assert!(link(3).contains("sni=de.example.com"), "{}", link(3));
    assert!(
        link(4).contains("@ir.example.com:8443?") && link(4).contains("sni=www.microsoft.com"),
        "{}",
        link(4)
    );
    // the tunnel off: only the server's own links, by the same names
    let mut off = t.clone();
    off.enabled = false;
    crate::tunnelapi::test_set(vec![off]);
    let straight = |l: &[crate::api::V2Conf]| -> Vec<String> {
        l[..3].iter().map(|c| c.link.clone()).collect()
    };
    assert_eq!(confs().len(), 3);
    assert_eq!(straight(&confs()), straight(&l2));
    // the tunnel of Trojan's port made with Iran-2: the copy goes through Iran-2, on the port it carries; VLESS
    // (443) is carried by no tunnel and gets no copy that would lead nowhere
    let t2 = crate::tunnelapi::Tunnel {
        id: "b".into(),
        entry: "ir2".into(),
        exit: "de".into(),
        tcp: vec!["9443:2083".into()],
        enabled: true,
        carries: crate::tunnelapi::Carries {
            tcp: vec![(9443, 2083)],
            udp: vec![],
        },
        ..Default::default()
    };
    crate::tunnelapi::test_set(vec![t2.clone()]);
    // an address typed before 3.61 (server or Xray's own) changes nothing
    app.db.set("srv_tunnel", &json!({ "de": { "on": true, "host": "old.example.com", "cores": { "xray": "old.example.com" } } }).to_string());
    let l = confs();
    assert_eq!(l.len(), 4, "{:?}", l);
    assert!(
        l[3].link.starts_with("trojan://") && l[3].link.contains("@ir2.example.com:9443?"),
        "{}",
        l[3].link
    );
    assert!(
        !l.iter().any(|x| x.link.contains("old.example.com")),
        "{:?}",
        l
    );
    // the app reads where each link goes and which two are one row
    let v = crate::api::xray_info(&app, &l);
    let a = v.as_array().unwrap();
    assert_eq!(
        a.iter()
            .map(|x| x["via"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["direct", "direct", "direct", "tunnel"]
    );
    assert_eq!(a[0]["group"], a[3]["group"]);
    assert_ne!(a[0]["group"], a[1]["group"]);
    assert_eq!(a[3]["exit_cc"], "DE");
    // the same tunnel moved to the other Iran server: the copy follows it at the next update
    let mut moved = t2.clone();
    moved.entry = "ir".into();
    crate::tunnelapi::test_set(vec![moved]);
    assert!(confs()[3].link.contains("@ir.example.com:9443?"));
    // an inbound the admin pointed at the Iran server by hand is a tunnel config too
    x.inbounds[1].link_host = "IR.example.com".into();
    app.db.set("xray_cfg", &serde_json::to_string(&x).unwrap());
    let l = confs();
    assert_eq!(
        l.iter().map(|c| c.via.as_str()).collect::<Vec<_>>(),
        vec!["direct", "direct", "tunnel", "tunnel"]
    );
    assert_eq!(l[2].name, "🇩🇪 Germany · 3 (🇮🇷 Tunnel)");
}

#[test]
fn a_cdn_domain_adds_a_link_beside_the_direct_one() {
    let (p, q) = reality_keys();
    let srv = XServer {
        server: "de".into(),
        address: "de.example.com".into(),
        ssl: true,
        cdn: "cdn.example.com".into(),
    };
    let ws = Inbound {
        id: "w".into(),
        server: "de".into(),
        enabled: true,
        protocol: "vless".into(),
        port: 443,
        network: "ws".into(),
        security: "tls".into(),
        path: "/ws".into(),
        alpn: "h2,http/1.1".into(),
        cdn: true,
        ..Default::default()
    };
    let grpc = Inbound {
        id: "g".into(),
        server: "de".into(),
        enabled: true,
        protocol: "trojan".into(),
        port: 2096,
        network: "grpc".into(),
        security: "tls".into(),
        service: "gx".into(),
        cdn: true,
        ..Default::default()
    };
    let plain = Inbound {
        id: "p".into(),
        server: "de".into(),
        enabled: true,
        protocol: "vmess".into(),
        port: 8080,
        network: "httpupgrade".into(),
        security: "none".into(),
        cdn: true,
        ..Default::default()
    };
    let reality = Inbound {
        id: "r".into(),
        server: "de".into(),
        enabled: true,
        protocol: "vless".into(),
        port: 443,
        network: "tcp".into(),
        security: "reality".into(),
        dest: "www.microsoft.com:443".into(),
        names: "www.microsoft.com".into(),
        private: p,
        public: q,
        short_ids: "abcd".into(),
        cdn: true,
        ..Default::default()
    };
    let s = XraySettings {
        on: true,
        servers: vec![srv],
        inbounds: vec![ws.clone(), grpc.clone(), plain.clone(), reality.clone()],
        ..Default::default()
    };
    let u = User {
        id: 3,
        username: "ali".into(),
        code: "99887766".into(),
        enabled: true,
        protocols: "xray".into(),
        ..test_user()
    };
    // the direct link keeps the server's own domain
    let d = link_with(&s, &ws, &u, "de.example.com").unwrap();
    assert!(
        d.contains("@de.example.com:443?") && !d.contains("cdn.example.com"),
        "{}",
        d
    );
    // the CDN copy: the CDN domain as address, Host and SNI; HTTP/1.1 for WebSocket
    let c = link_cdn(&s, &ws, &u).unwrap();
    assert!(
        c.contains("@cdn.example.com:443?")
            && c.contains("host=cdn.example.com")
            && c.contains("sni=cdn.example.com")
            && c.contains("alpn=http%2F1.1"),
        "{}",
        c
    );
    let g = link_cdn(&s, &grpc, &u).unwrap();
    assert!(
        g.contains("@cdn.example.com:2096?")
            && g.contains("sni=cdn.example.com")
            && !g.contains("alpn="),
        "{}",
        g
    );
    assert!(link_cdn(&s, &plain, &u).unwrap().starts_with("vmess://"));
    // REALITY never goes through the CDN, even with the switch on
    assert!(link_cdn(&s, &reality, &u).is_none());
    assert_eq!(
        cdn_unfit(&reality, "cdn.example.com"),
        "REALITY cannot go through a CDN"
    );
    // switch off, no CDN domain, a port the CDN does not pass, a Host of its own: no copy
    assert!(link_cdn(
        &s,
        &Inbound {
            cdn: false,
            ..ws.clone()
        },
        &u
    )
    .is_none());
    let s2 = XraySettings {
        servers: vec![XServer {
            server: "de".into(),
            address: "de.example.com".into(),
            ..Default::default()
        }],
        ..s.clone()
    };
    assert!(link_cdn(&s2, &ws, &u).is_none());
    assert!(link_cdn(
        &s,
        &Inbound {
            port: 9443,
            ..ws.clone()
        },
        &u
    )
    .is_none());
    assert!(link_cdn(
        &s,
        &Inbound {
            host: "de.example.com".into(),
            ..ws.clone()
        },
        &u
    )
    .is_none());
    assert!(link_cdn(
        &s,
        &Inbound {
            host: "cdn.example.com".into(),
            ..ws.clone()
        },
        &u
    )
    .is_some());
    // the server: 3.85: Cloudflare's header is trusted only on a CDN-only inbound (its port open to the CDN alone,
    // every link through its CDN address); an inbound users can also reach directly never trusts it, or a
    // direct client could write any address there
    let users = vec![u.clone()];
    assert!(inbound_json(&ws, &users)["streamSettings"]["sockopt"].is_null());
    let only = Inbound {
        cdn_only: true,
        cdn_address: "cdn.example.com".into(),
        ..ws.clone()
    };
    assert_eq!(
        inbound_json(&only, &users)["streamSettings"]["sockopt"]["trustedXForwardedFor"],
        json!(["CF-Connecting-IP"])
    );
    assert!(inbound_json(
        &Inbound {
            cdn_address: String::new(),
            ..only.clone()
        },
        &users
    )["streamSettings"]["sockopt"]
        .is_null());
    assert!(inbound_json(&reality, &users)["streamSettings"]["sockopt"].is_null());
    // a CDN-only inbound without a CDN address is refused
    let mut no_addr = Inbound {
        cdn_only: true,
        ..ws.clone()
    };
    assert!(check_cdn_address(&s, &mut no_addr)
        .unwrap_err()
        .contains("CDN address"));
    let mut ok = only.clone();
    assert!(check_cdn_address(&s, &mut ok).is_ok());
}

#[test]
fn ss2022_keys_have_the_right_size() {
    assert_eq!(
        crate::util::b64decode(&ss_user_key(
            &User {
                code: "x".into(),
                ..Default::default()
            },
            "2022-blake3-aes-128-gcm"
        ))
        .unwrap()
        .len(),
        16
    );
    assert_eq!(
        crate::util::b64decode(&ss_user_key(
            &User {
                code: "x".into(),
                ..Default::default()
            },
            "2022-blake3-aes-256-gcm"
        ))
        .unwrap()
        .len(),
        32
    );
}

/// An inbound that reached its limit runs again when its next day begins
#[test]
fn the_traffic_of_an_inbound_starts_again_with_its_period() {
    let app = crate::test_app();
    let ib = |id: &str, reset: &str| Inbound {
        id: id.into(),
        total_gb: 1.0,
        more: InMore {
            reset: reset.into(),
            ..Default::default()
        },
        ..Default::default()
    };
    save(
        &app,
        &XraySettings {
            inbounds: vec![ib("daily", "day"), ib("never", "")],
            ..Default::default()
        },
    );
    let full = HashMap::from([("daily", 2i64 << 30), ("never", 2 << 30)]);
    app.db
        .set("xray_ibt", &serde_json::to_string(&full).unwrap());
    let left = |t: i64| {
        start_again(&app, t);
        let mut v: Vec<String> = ib_traffic(&app).into_keys().collect();
        v.sort();
        v
    };
    let noon = 1_797_940_800;
    assert_eq!(
        left(noon),
        ["daily", "never"],
        "told to count by the day just now"
    );
    assert_eq!(left(noon + 3600), ["daily", "never"]);
    assert_eq!(left(noon + 13 * 3600), ["never"]);
}

/// The admin's own two kinds: no users in them, no links, and what they listen on is known
#[test]
fn a_tunnel_and_a_proxy_of_the_admins_carry_no_users() {
    let app = crate::test_app();
    let u = app
        .db
        .create_user("ali", 0.0, 30, 1, "xray", "", "", 0)
        .unwrap();
    let mut t = Inbound {
        id: "t".into(),
        protocol: "tunnel".into(),
        port: 9000,
        network: "tcp".into(),
        security: "none".into(),
        ..Default::default()
    };
    t.more.to = "example.com".into();
    t.more.to_port = 80;
    t.more.nets = "udp".into();
    let v = inbound_json(&t, std::slice::from_ref(&u));
    assert_eq!(v["protocol"], "dokodemo-door");
    assert_eq!(
        v["settings"],
        json!({ "address": "example.com", "port": 80, "network": "udp" })
    );
    assert_eq!(ib_sockets(&t), (false, true));
    let mut m = Inbound {
        protocol: "mixed".into(),
        ..t.clone()
    };
    (m.more.user, m.more.pass) = ("admin".into(), "secret".into());
    let v = inbound_json(&m, std::slice::from_ref(&u));
    assert_eq!(v["settings"]["auth"], "password");
    assert_eq!(
        v["settings"]["accounts"],
        json!([{ "user": "admin", "pass": "secret" }])
    );
    assert_eq!(ib_sockets(&m), (true, true));
    for x in [&t, &m] {
        assert!(link_with(&XraySettings::default(), x, &u, "1.2.3.4").is_none());
        assert!(inbound_json(x, &[])["settings"]["clients"].is_null());
    }
}

/// An outbound written by hand in the form of before Xray 26.12 goes out as Xray takes it now; one that is new already stays;
/// `nested` is the way back for the app that still reads the older one
#[test]
fn an_older_outbound_is_written_as_xray_takes_it() {
    let turned = |mut o: Value| {
        flat(&mut o);
        o
    };
    for (old, new) in [
        (
            json!({ "protocol": "vless", "settings": { "vnext": [{ "address": "a.example", "port": 443, "users": [{ "id": "u", "encryption": "none", "flow": "f" }] }] },
                "mux": { "enabled": true, "concurrency": -1, "xudpConcurrency": 16, "xudpProxyUDP443": "reject" } }),
            json!({ "protocol": "vless", "settings": { "address": "a.example", "port": 443, "id": "u", "encryption": "none", "flow": "f",
                "multiplex": { "maxInnerConns": 0, "xudpMaxInnerConns": 16, "xudpProxyUDP443": "reject" } } }),
        ),
        (
            json!({ "protocol": "socks", "settings": { "servers": [{ "address": "a.example", "port": 1080, "users": [{ "user": "u", "pass": "p" }] }] }, "mux": { "enabled": true } }),
            json!({ "protocol": "socks", "settings": { "address": "a.example", "port": 1080, "user": "u", "pass": "p" } }),
        ),
        (
            json!({ "protocol": "trojan", "settings": { "servers": [{ "address": "a.example", "port": 443, "password": "p" }] } }),
            json!({ "protocol": "trojan", "settings": { "address": "a.example", "port": 443, "password": "p" } }),
        ),
        (
            json!({ "protocol": "freedom", "settings": {} }),
            json!({ "protocol": "freedom", "settings": {} }),
        ),
    ] {
        assert_eq!(turned(old), new);
        assert_eq!(turned(new.clone()), new);
    }
    let link = "vless://11111111-2222-4333-8444-555555555555@1.2.3.4:443?type=tcp#x";
    let new = link_outbound(link).unwrap();
    let mut old = new.clone();
    nested(&mut old);
    assert_eq!(
        old["settings"]["vnext"][0]["users"][0]["id"],
        new["settings"]["id"]
    );
    assert_eq!(turned(old), new);
    // one of the panel's own custom outbounds
    let s = XraySettings {
        outbounds: r#"[{"tag":"x","protocol":"trojan","settings":{"servers":[{"address":"a.example","port":443,"password":"p"}]}}]"#.into(),
        ..Default::default()
    };
    assert_eq!(
        build_config(&s, "local", &[])["outbounds"][0]["settings"]["address"],
        "a.example"
    );
}
