//! Tests of inbounds behind a CDN
use super::*;

fn ws_tls(cdn_address: &str) -> Inbound {
    Inbound {
        id: "c1".into(),
        remark: "DE".into(),
        enabled: true,
        server: "local".into(),
        protocol: "vless".into(),
        port: 443,
        network: "ws".into(),
        security: "tls".into(),
        path: "/ws".into(),
        cdn_address: cdn_address.into(),
        ..Default::default()
    }
}

fn settings_with(ibs: Vec<Inbound>, cdn: &str) -> XraySettings {
    XraySettings {
        on: true,
        servers: vec![XServer {
            server: "local".into(),
            address: "203.0.113.9".into(),
            cdn: cdn.into(),
            ..Default::default()
        }],
        inbounds: ibs,
        secret: "s".into(),
        ..Default::default()
    }
}

fn user() -> User {
    User {
        id: 7,
        username: "ali".into(),
        code: "1234567890".into(),
        enabled: true,
        protocols: "xray,hy2".into(),
        limit_gb: 10.0,
        ..Default::default()
    }
}

fn outbound_of(l: &str) -> Value {
    link_outbound(l).unwrap()
}

/// VLESS encryption: the server gets its private key, the link the public one, and nothing shows the private one
#[test]
fn an_encrypted_vless_gives_each_side_its_own_key() {
    let app = crate::test_app();
    let u = user();
    let s = settings_with(vec![], "");
    let mut ib = ws_tls("");
    assert_eq!(inbound_json(&ib, &[])["settings"]["decryption"], "none");
    (ib.enc_private, ib.enc_public) = reality_keys();
    ib.vless_enc = "random".into();
    let mut v = inbound_json(&ib, &[]);
    assert_eq!(
        v["settings"]["decryption"],
        format!("mlkem768x25519plus.random.600s.{}", ib.enc_private)
    );
    let l = link(&app, &s, &ib, &u).unwrap();
    assert!(!l.contains(&ib.enc_private));
    let o = outbound_of(&l);
    assert_eq!(
        o["settings"]["encryption"],
        format!("mlkem768x25519plus.random.0rtt.{}", ib.enc_public)
    );
    mask_private(&mut v);
    assert!(!v.to_string().contains(&ib.enc_private));
    // switched off: the keys stay, nothing uses them
    ib.vless_enc.clear();
    assert_eq!(inbound_json(&ib, &[])["settings"]["decryption"], "none");
    assert!(link(&app, &s, &ib, &u).unwrap().contains("encryption=none"));
}

/// A site found to be on a CDN is called so only while the inbound still points at it
#[test]
fn a_changed_target_is_no_relay_any_more() {
    let mut ib = Inbound {
        id: "relay-test".into(),
        security: "reality".into(),
        dest: "www.example.com:443".into(),
        ..Default::default()
    };
    relays().lock().unwrap_or_else(|e| e.into_inner()).insert(
        ib.id.clone(),
        ("www.example.com:443".into(), "Cloudflare".into()),
    );
    assert_eq!(relay_of(&ib), "Cloudflare");
    ib.dest = "www.samsung.com:443".into();
    assert_eq!(relay_of(&ib), "");
}

#[test]
fn a_cdn_address_is_dialled_with_the_cdn_domain_as_host_and_sni() {
    let app = crate::test_app();
    let u = user();
    // a domain behind the CDN: dialled, and it is also the Host and the SNI
    let s = settings_with(vec![], "");
    let ib = ws_tls("Edge.Example.com.");
    let mut checked = ib.clone();
    check_cdn_address(&s, &mut checked).unwrap();
    assert_eq!(checked.cdn_address, "edge.example.com");
    let o = outbound_of(&link(&app, &s, &checked, &u).unwrap());
    assert_eq!(o["settings"]["address"], "edge.example.com");
    assert_eq!(o["settings"]["port"], 443);
    assert_eq!(
        o["streamSettings"]["wsSettings"]["host"],
        "edge.example.com"
    );
    assert_eq!(
        o["streamSettings"]["tlsSettings"]["serverName"],
        "edge.example.com"
    );
    assert_eq!(
        o["streamSettings"]["tlsSettings"]["alpn"],
        json!(["http/1.1"])
    );
    // a clean CDN IP: dialled, the CDN domain comes from the server's CDN domain
    let s = settings_with(vec![], "front.example.com");
    let mut ip = ws_tls("104.16.1.1");
    check_cdn_address(&s, &mut ip).unwrap();
    let o = outbound_of(&link(&app, &s, &ip, &u).unwrap());
    assert_eq!(o["settings"]["address"], "104.16.1.1");
    assert_eq!(
        o["streamSettings"]["wsSettings"]["host"],
        "front.example.com"
    );
    assert_eq!(
        o["streamSettings"]["tlsSettings"]["serverName"],
        "front.example.com"
    );
    // no CDN address: straight to the server's own address
    let o = outbound_of(&link(&app, &s, &ws_tls(""), &u).unwrap());
    assert_eq!(o["settings"]["address"], "203.0.113.9");
}

#[test]
fn a_cdn_address_is_refused_where_a_cdn_cannot_carry_the_inbound() {
    let s = settings_with(vec![], "");
    let check = |ib: Inbound| check_cdn_address(&s, &mut ib.clone());
    assert!(check(ws_tls("")).is_ok());
    for bad in [
        "a b.example.com",
        "exa_mple.com",
        "https://edge.example.com",
        "edge.example.com/x",
        "localhost",
        &"a".repeat(300),
    ] {
        assert!(check(ws_tls(bad)).is_err(), "{}", bad);
    }
    let r = check(Inbound {
        security: "reality".into(),
        network: "tcp".into(),
        ..ws_tls("edge.example.com")
    });
    assert_eq!(r.unwrap_err(), "REALITY cannot go through a CDN");
    assert!(check(Inbound {
        network: "tcp".into(),
        ..ws_tls("edge.example.com")
    })
    .is_err());
    assert!(check(Inbound {
        protocol: "shadowsocks".into(),
        ..ws_tls("edge.example.com")
    })
    .is_err());
    assert!(check(Inbound {
        port: 8444,
        ..ws_tls("edge.example.com")
    })
    .is_err());
    assert!(check(Inbound {
        link_host: "x.example.com".into(),
        ..ws_tls("edge.example.com")
    })
    .is_err());
    // an IP alone does not say which domain the CDN serves
    assert!(check(ws_tls("104.16.1.1")).is_err());
    assert!(check(Inbound {
        host: "front.example.com".into(),
        ..ws_tls("104.16.1.1")
    })
    .is_ok());
}

#[test]
fn with_a_cdn_address_every_link_and_config_goes_through_it() {
    let app = crate::test_app();
    let u = app
        .db
        .create_user("ali", 10.0, 30, 1, "xray", "", "", 0)
        .unwrap();
    let s = settings_with(
        vec![
            ws_tls("edge.example.com"),
            Inbound {
                id: "d1".into(),
                port: 2096,
                ..ws_tls("")
            },
        ],
        "front.example.com",
    );
    app.db.set("xray_cfg", &serde_json::to_string(&s).unwrap());
    let m = links_meta(&app, &u);
    // the CDN inbound: one link, through the CDN (no direct or server-CDN copy); the other: direct + its server-CDN copy is off
    let c1: Vec<&LinkMeta> = m.iter().filter(|x| x.group.ends_with(":c1")).collect();
    assert_eq!(c1.len(), 1);
    assert_eq!(c1[0].via, crate::api::Via::Cdn);
    assert!(
        c1[0].link.contains("@edge.example.com:443"),
        "{}",
        c1[0].link
    );
    let d1: Vec<&LinkMeta> = m.iter().filter(|x| x.group.ends_with(":d1")).collect();
    assert_eq!((d1.len(), d1[0].via), (1, crate::api::Via::Direct));
    assert!(d1[0].link.contains("@203.0.113.9:2096"), "{}", d1[0].link);
    // the full client configs follow the subscription
    let cfgs: Vec<Value> = crate::api::xray_confs(&app, &u)
        .iter()
        .map(|c| client_config(&app, &c.name, &c.link).unwrap())
        .collect();
    assert_eq!(cfgs.len(), 2);
    let addr = |c: &Value| {
        c["outbounds"][0]["settings"]["address"]
            .as_str()
            .unwrap_or("")
            .to_string()
    };
    // the straight one is listed before the one through the CDN
    assert_eq!(addr(&cfgs[0]), "203.0.113.9");
    assert_eq!(addr(&cfgs[1]), "edge.example.com");
    for c in &cfgs {
        assert_eq!(c["outbounds"][0]["tag"], "proxy");
        assert_eq!(c["inbounds"][0]["listen"], "127.0.0.1");
        assert_eq!(c["inbounds"][0]["port"], CLIENT_SOCKS_PORT);
        assert!(c["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["tag"] == "direct"));
        assert!(c["dns"]["servers"]
            .as_array()
            .is_some_and(|d| !d.is_empty()));
    }
    // a link that is not ours cannot become a config
    assert!(client_config(&app, "x", "http://203.0.113.9/").is_err());
}
