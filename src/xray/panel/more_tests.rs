//! Tests of `more`
use super::*;

fn map(v: Value) -> serde_json::Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn ib(protocol: &str, network: &str, security: &str) -> Inbound {
    Inbound {
        id: "a".into(),
        protocol: protocol.into(),
        network: network.into(),
        security: security.into(),
        remark: "DE".into(),
        port: 443,
        ..Default::default()
    }
}

#[test]
fn an_overlay_joins_objects_and_replaces_the_rest() {
    let mut v = json!({ "a": { "x": 1, "y": [1, 2] }, "b": 2 });
    lay_over(
        &mut v,
        &map(json!({ "a": { "y": [3], "z": { "q": 1 } }, "c": null })),
    );
    assert_eq!(
        v,
        json!({ "a": { "x": 1, "y": [3], "z": { "q": 1 } }, "b": 2, "c": null })
    );
    let mut n = Value::Null;
    lay_over(&mut n, &map(json!({ "k": 1 })));
    assert_eq!(n, json!({ "k": 1 }));
}

#[test]
fn a_typing_mistake_is_not_swallowed_by_xray_in_silence() {
    let good = InMore {
        xhttp: map(
            json!({ "scMaxEachPostBytes": "500000-1000000", "xmux": { "maxConcurrency": "16-32" } }),
        ),
        sock: map(json!({ "tcpKeepAliveIdle": 60, "tcpCongestion": "bbr" })),
        mask: map(
            json!({ "udp": [{ "type": "mkcp-legacy", "settings": { "header": "dns", "value": "www.example.com" } }] }),
        ),
        headers: BTreeMap::from([("X-A".to_string(), "b".to_string())]),
        ..Default::default()
    };
    let x = ib("vless", "xhttp", "tls");
    assert_eq!(good.clone().check(&x), Ok(()));
    for bad in [
        InMore {
            xhttp: map(json!({ "scMaxEachPostByte": 1 })),
            ..Default::default()
        },
        InMore {
            xhttp: map(json!({ "path": "/x" })),
            ..Default::default()
        },
        InMore {
            sock: map(json!({ "tcpKeepAlive": 1 })),
            ..Default::default()
        },
        InMore {
            mask: map(json!({ "udp": [{ "type": "dns" }] })),
            ..Default::default()
        },
        InMore {
            mask: map(json!({ "tcp": {} })),
            ..Default::default()
        },
        InMore {
            headers: BTreeMap::from([("Host".to_string(), "a".to_string())]),
            ..Default::default()
        },
        InMore {
            headers: BTreeMap::from([("A".to_string(), "a\r\nB: c".to_string())]),
            ..Default::default()
        },
        InMore {
            json: map(json!({ "port": 1 })),
            ..Default::default()
        },
        InMore {
            json: map(json!({ "settings": { "clients": [] } })),
            ..Default::default()
        },
        InMore {
            tls_max: "1.4".into(),
            ..Default::default()
        },
        InMore {
            ciphers: "A;B".into(),
            ..Default::default()
        },
        InMore {
            ech: "x".into(),
            ..Default::default()
        },
        InMore {
            reset: "year".into(),
            ..Default::default()
        },
        InMore {
            ext: vec![ExtAddr {
                host: "a b".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
    ] {
        assert!(bad.clone().check(&x).is_err(), "{:?}", bad);
    }
    // a proxy is never open to everybody, and a tunnel leads somewhere
    let mut m = InMore::default();
    m.check(&ib("mixed", "tcp", "none")).unwrap();
    assert!(m.user.len() >= 8 && m.pass.len() >= 8);
    assert!(InMore::default()
        .check(&ib("tunnel", "tcp", "none"))
        .is_err());
}

#[test]
fn nothing_set_is_nothing_written() {
    for (n, s) in [("tcp", "reality"), ("xhttp", "tls"), ("kcp", "none")] {
        let x = ib("vless", n, s);
        let was = json!({ "network": n, "tlsSettings": {}, "realitySettings": {} });
        let mut st = was.clone();
        into_stream(&x, &mut st);
        assert_eq!(st, was);
        let mut v = json!({ "tag": "in-a" });
        into_inbound(&x, &mut v);
        assert_eq!(v, json!({ "tag": "in-a" }));
        assert!(into_link(&x, s).is_empty());
    }
}

#[test]
fn both_sides_hear_of_what_both_must_know() {
    let mut x = ib("vless", "xhttp", "tls");
    x.x_padding = "50-90".into();
    x.more = InMore {
        xhttp: map(json!({ "noSSEHeader": true, "scMaxEachPostBytes": 9 })),
        ech_keys: "SECRET".into(),
        ech_list: "LIST".into(),
        ..Default::default()
    };
    let mut st =
        json!({ "network": "xhttp", "xhttpSettings": { "path": "/p" }, "tlsSettings": {} });
    into_stream(&x, &mut st);
    assert_eq!(
        st["xhttpSettings"],
        json!({ "path": "/p", "noSSEHeader": true, "scMaxEachPostBytes": 9 })
    );
    assert_eq!(st["tlsSettings"]["echServerKeys"], "SECRET");
    let l = into_link(&x, "tls");
    let get = |k: &str| l.iter().find(|x| x.0 == k).map(|x| x.1.clone());
    assert_eq!(get("x_padding_bytes").as_deref(), Some("50-90"));
    let extra: Value = serde_json::from_str(&get("extra").unwrap()).unwrap();
    assert_eq!(
        extra,
        json!({ "scMaxEachPostBytes": 9, "xPaddingBytes": "50-90" })
    );
    assert_eq!(get("ech").as_deref(), Some("LIST"));
    assert!(!l.iter().any(|x| x.1.contains("SECRET")));
    // a TLS of the CDN in front has nothing to do with the server's
    x.security = "none".into();
    assert!(!into_link(&x, "tls").iter().any(|x| x.0 == "ech"));
    // REALITY's second signature: the seed stays on the server
    let mut r = ib("vless", "tcp", "reality");
    r.more = InMore {
        mldsa: true,
        mldsa_seed: "SEED".into(),
        mldsa_verify: "VERIFY".into(),
        free_mb: 2,
        then_kb: 10,
        ..Default::default()
    };
    assert_eq!(
        into_link(&r, "reality"),
        vec![("pqv", "VERIFY".to_string())]
    );
    let mut st = json!({ "realitySettings": {} });
    into_stream(&r, &mut st);
    assert_eq!(st["realitySettings"]["mldsa65Seed"], "SEED");
    assert_eq!(
        st["realitySettings"]["limitFallbackDownload"],
        json!({ "afterBytes": 2 << 20, "bytesPerSec": 10 << 10, "burstBytesPerSec": 40 << 10 })
    );
}

#[test]
fn another_address_changes_only_the_way_there() {
    let mut x = ib("vless", "ws", "tls");
    x.sni = "de.example.com".into();
    x.cdn_address = "cdn.example.com".into();
    let e = ExtAddr {
        name: "Relay".into(),
        host: "ir.example.com".into(),
        port: 8443,
        sni: "front.example.com".into(),
        ..Default::default()
    };
    let v = e.view(&x);
    assert_eq!(
        (v.link_host.as_str(), v.link_port, v.link_sni.as_str()),
        ("ir.example.com", 8443, "front.example.com")
    );
    assert_eq!((v.remark.as_str(), v.path == x.path), ("DE · Relay", true));
    assert!(v.cdn_address.is_empty());
    let plain = ExtAddr {
        host: "1.2.3.4".into(),
        tls: "none".into(),
        ..Default::default()
    };
    assert_eq!(plain.view(&x).security, "none");
}

#[test]
fn the_apps_refuse_what_xray_refuses() {
    assert!(!refused_by_apps(&ib("vless", "ws", "none")).is_empty());
    assert!(!refused_by_apps(&ib("trojan", "tcp", "none")).is_empty());
    let mut x = ib("vless", "kcp", "none");
    x.vless_enc = "random".into();
    assert!(refused_by_apps(&x).is_empty());
    let mut cdn = ib("vless", "ws", "none");
    cdn.link_tls = true;
    for ok in [
        cdn,
        ib("vless", "tcp", "reality"),
        ib("vmess", "ws", "none"),
        ib("shadowsocks", "tcp", "none"),
    ] {
        assert!(refused_by_apps(&ok).is_empty());
    }
}

#[test]
fn a_period_ends_at_midnight_on_monday_and_on_the_first() {
    // 2026-12-22 (a Tuesday) 10:00 UTC
    let t = 1_797_933_600;
    let day = 86_400;
    assert_eq!(period("day", t), period("day", t + 13 * 3600));
    assert_ne!(period("day", t), period("day", t + 15 * 3600));
    // Monday 21 to Sunday 27
    assert_eq!(period("week", t - day), period("week", t + 5 * day));
    assert_ne!(period("week", t - 2 * day), period("week", t));
    assert_ne!(period("week", t + 6 * day), period("week", t));
    // December 1 to 31
    assert_eq!(period("month", t - 21 * day), period("month", t + 9 * day));
    assert_ne!(period("month", t - 22 * day), period("month", t));
    assert_ne!(period("month", t + 10 * day), period("month", t));
    // February of a leap year has a 29th (2028-02-29 and 2028-03-01)
    let leap = 1_835_395_200;
    assert_ne!(period("month", leap), period("month", leap + day));
    assert_eq!(period("month", leap), period("month", leap - 28 * day));
    assert_eq!(period("", t), 0);
}
