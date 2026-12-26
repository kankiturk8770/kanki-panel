use super::*;
use serde_json::{json, Value};

fn wg(awg: bool) -> WgConf {
    let k = || crate::wg::genkey().0;
    let params: &[(&str, &str)] = if awg {
        &[
            ("Jc", "4"),
            ("Jmin", "40"),
            ("Jmax", "70"),
            ("S1", "15"),
            ("S2", "68"),
            ("S3", "20"),
            ("S4", "9"),
            ("H1", "100000-200000"),
            ("H2", "300000-400000"),
            ("H3", "500000-600000"),
            ("H4", "700000-800000"),
            ("I1", "<b 0xc7000000010800><r 40><t>"),
        ]
    } else {
        &[]
    };
    WgConf {
        awg,
        key: k(),
        ip: "10.66.0.7".into(),
        dns: "1.1.1.1".into(),
        mtu: 1320,
        params: params
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
        peer: crate::wg::genkey().1,
        psk: k(),
        endpoint: "de.example.com:51820".into(),
        keepalive: 25,
    }
}

/// The link carries what the file says, the DNS servers too (an app that got none sent the names past the tunnel)
#[test]
fn a_wireguard_link_names_the_dns_servers() {
    let mut c = wg(false);
    c.dns = "1.1.1.1, 2606:4700::1111".into();
    let link = c.uri("x y");
    let (_, query) = link.split_once('?').unwrap();
    let (query, name) = query.split_once('#').unwrap();
    assert_eq!(name, "x%20y");
    let of = |k: &str| query.split('&').find_map(|p| p.strip_prefix(k));
    assert_eq!(of("dns="), Some("1.1.1.1%2C2606%3A4700%3A%3A1111"));
    assert_eq!(of("mtu="), Some(c.mtu.to_string().as_str()));
    c.dns.clear();
    assert!(!c.uri("x").contains("dns="));
}

/// Every kind of link the panel makes, and both tunnels
fn sample() -> Vec<Entry> {
    let id = "b831381d-6324-4d53-ad4f-8cda48b30811";
    let pbk = crate::xray::panel::reality_keys().1;
    let ss = |m: &str, p: &str| crate::util::b64(format!("{}:{}", m, p).as_bytes());
    let k16 = crate::util::b64(&[7u8; 16]);
    let vmess = |v: Value| format!("vmess://{}", crate::util::b64(v.to_string().as_bytes()));
    let links = [
        format!("vless://{id}@de.example.com:443?type=tcp&security=reality&sni=www.example.org&fp=chrome&pbk={pbk}&sid=ab12&spx=%2F&flow=xtls-rprx-vision&encryption=none#REALITY"),
        format!("vless://{id}@de.example.com:444?type=xhttp&security=reality&path=%2Fx&mode=auto&sni=www.example.org&fp=chrome&pbk={pbk}&sid=ab12&extra=%7B%22xPaddingBytes%22%3A%22100-900%22%7D&encryption=none#XHTTP"),
        format!("vless://{id}@de.example.com:445?type=grpc&security=reality&serviceName=s&mode=gun&sni=www.example.org&fp=chrome&pbk={pbk}&sid=ab12&encryption=none#gRPC"),
        format!("vless://{id}@cdn.example.com:2087?type=ws&security=tls&path=%2Fw&host=cdn.example.com&sni=cdn.example.com&fp=chrome&alpn=http%2F1.1&fragment=1-3,10-20,5&encryption=none#WS"),
        format!("vless://{id}@de.example.com:447?type=kcp&security=none&encryption=mlkem768x25519plus.random.0rtt.{pbk}#mKCP"),
        format!("vless://{id}@de.example.com:448?type=xhttp&security=none&path=%2F&mode=auto&encryption=mlkem768x25519plus.random.0rtt.{pbk}#XHTTP-ENC"),
        "trojan://pass%2F1@de.example.com:449?type=tcp&security=tls&sni=de.example.com&fp=firefox&alpn=h2%2Chttp%2F1.1#Trojan".to_string(),
        "trojan://pass@de.example.com:450?type=grpc&security=tls&serviceName=t&sni=de.example.com&fp=chrome#Trojan".to_string(),
        vmess(json!({ "v": "2", "ps": "VMess", "add": "de.example.com", "port": "451", "id": id, "aid": "0", "scy": "auto", "net": "httpupgrade", "type": "none", "host": "a.example.com", "path": "/u", "tls": "tls", "sni": "a.example.com", "fp": "chrome" })),
        format!("ss://{}@de.example.com:452#SS", ss("aes-256-gcm", "secret")),
        format!("ss://{}@[2001:db8::5]:453#SS2022", ss("2022-blake3-aes-128-gcm", &format!("{k16}:{k16}"))),
        "hysteria2://p%40ss@de.example.com:8443/?sni=de.example.com&obfs=salamander&obfs-password=o%2B&mport=20000-20100#HY2".to_string(),
        "hysteria2://pass@192.0.2.9:8443/?insecure=1&pinSHA256=aa11bb22cc33dd44ee55ff66aa11bb22cc33dd44ee55ff66aa11bb22cc33dd44&obfs=gecko&obfs-password=x#GECKO".to_string(),
    ];
    let mut v: Vec<Entry> = links
        .iter()
        .map(|l| {
            let l = read_link(l).unwrap();
            Entry {
                name: l.name.clone(),
                kind: Kind::Link(l),
            }
        })
        .collect();
    for awg in [true, false] {
        v.push(Entry {
            name: if awg {
                "🇮🇷→🇩🇪 AWG"
            } else {
                "🇮🇷→🇩🇪 WG"
            }
            .into(),
            kind: Kind::Wg(wg(awg)),
        });
    }
    unique(&mut v);
    v
}

#[test]
fn an_app_gets_the_form_it_reads() {
    for (ua, f) in [
        ("v2rayNG/2.3.15", Format::Links),
        ("v2rayN/7.25", Format::Links),
        (
            "HiddifyNext/5.9 (android) like ClashMeta v2ray sing-box",
            Format::Links,
        ),
        (
            "NekoBox/Android/1.4.2 (Prefer ClashMeta Format)",
            Format::Links,
        ),
        ("Streisand", Format::Links),
        ("Happ/3.1", Format::Links),
        ("Shadowrocket/2701 CFNetwork/1568", Format::Links),
        ("something new", Format::Links),
        ("clash-verge/v2.6.0", Format::Clash),
        ("ClashMetaForAndroid/2.11", Format::Clash),
        ("FlClash/v0.9.7 clash-verge Platform/android", Format::Clash),
        ("mihomo/1.19", Format::Clash),
        ("Stash/3.0", Format::Clash),
        (
            "SFA/1.12.4 (Build 5; sing-box 1.12.4)",
            Format::SingBox((1, 12)),
        ),
    ] {
        assert_eq!(Format::of_app(ua), f, "{}", ua);
    }
    assert_eq!(Format::named("Mihomo"), Some(Format::Clash));
    assert_eq!(Format::named("exe"), None);
}

#[test]
fn names_stay_apart() {
    let e = sample();
    let names: std::collections::HashSet<&str> = e.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names.len(), e.len());
    assert!(names.contains("Trojan 2"));
}

#[test]
fn clash_has_everything_it_can_run() {
    let y = clash::config(&sample(), "");
    // mKCP has no counterpart there: left out, not broken
    assert!(!y.contains("mKCP"));
    for want in [
        "  - name: \"REALITY\"\n    type: \"vless\"\n    server: \"de.example.com\"\n    port: 443\n",
        "v2ray-http-upgrade: true",
        "x-padding-bytes: \"100-900\"",
        "encryption: \"mlkem768x25519plus.random.0rtt.",
        "ports: \"20000-20100\"",
        "fingerprint: \"aa11bb22",
        "h1: \"100000-200000\"",
        "jc: 4\n",
        "s3: 20\n",
        "ip: \"10.66.0.7\"",
        "server: \"2001:db8::5\"",
        "password: \"pass/1\"",
        "  - \"MATCH,KANKI\"\n",
    ] {
        assert!(y.contains(want), "{}\n{}", want, y);
    }
    // an account that has run out: a config that loads, says why, and lets nothing out beside the VPN
    let y = clash::config(&[], "Expired");
    assert!(
        y.contains("name: \"Expired\"")
            && y.contains("- \"REJECT\"")
            && y.contains("MATCH,Expired")
    );
}

#[test]
fn sing_box_gets_what_its_version_knows() {
    let tags = |v: singbox::Version| -> Vec<String> {
        let c = singbox::config(&sample(), v);
        c["outbounds"][1]["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect()
    };
    let new = tags((1, 14));
    for (name, has) in [
        ("REALITY", true),
        ("WS", true),
        ("HY2", true),
        ("GECKO", true),
        ("🇮🇷→🇩🇪 WG", true),
        ("🇮🇷→🇩🇪 AWG", false),
        ("XHTTP", false),
        ("mKCP", false),
        ("XHTTP-ENC", false),
    ] {
        assert_eq!(new.iter().any(|t| t == name), has, "{}", name);
    }
    assert!(!tags((1, 12)).iter().any(|t| t == "GECKO"));
    let c = singbox::config(&sample(), (1, 14));
    assert_eq!(c["endpoints"][0]["type"], "wireguard");
    assert_eq!(c["dns"]["servers"][0]["type"], "https");
    let c = singbox::config(&sample(), (1, 10));
    assert!(c["endpoints"].is_null());
    assert_eq!(
        c["dns"]["servers"][0]["address"],
        "https://1.1.1.1/dns-query"
    );
    // nothing to give: nothing goes out either
    let c = singbox::config(&[], (1, 14));
    let rules = c["route"]["rules"].as_array().unwrap();
    assert_eq!(rules.last().unwrap()["action"], "reject");
}

/// An account with a config of every tunnel on one server, asked by every app
#[tokio::test]
async fn one_link_answers_every_app() {
    use tower::ServiceExt;
    let app = crate::test_app();
    let u = app
        .db
        .create_user("ali", 10.0, 30, 1, "xray,hy2", "", "", 0)
        .unwrap();
    app.db.set("support", "@kanki_help");
    app.db
        .exec(
            "UPDATE users SET used_bytes=1073741824 WHERE id=?1",
            &[&u.id],
        )
        .unwrap();
    let u = app.db.user(u.id).unwrap();
    let path = format!("/sub/h/{}", crate::sublink::hash_of(&app, &u));
    let get = |q: &str, ua: &str| {
        let r = axum::http::Request::get(format!("{}{}", path, q))
            .header("user-agent", ua)
            .body(axum::body::Body::empty())
            .unwrap();
        let app = app.clone();
        async move {
            let r = crate::api::master_router(app).oneshot(r).await.unwrap();
            let head = r.headers().clone();
            let status = r.status();
            let b = axum::body::to_bytes(r.into_body(), 4 << 20).await.unwrap();
            (status, head, String::from_utf8_lossy(&b).to_string())
        }
    };
    let (_, h, b) = get("", "clash-verge/v2.6.0").await;
    assert!(b.contains("proxy-groups:"), "{}", b);
    for (k, v) in [
        (
            "subscription-userinfo",
            "upload=0; download=1073741824; total=10737418240;",
        ),
        ("profile-update-interval", "12"),
        ("support-url", "https://t.me/kanki_help"),
        ("profile-title", "base64:"),
        ("profile-web-page-url", "/sub/h/"),
        ("content-disposition", "KANKI-ali.yaml"),
        ("cache-control", "no-store"),
    ] {
        let got = h.get(k).unwrap().to_str().unwrap();
        assert!(got.contains(v), "{}: {}", k, got);
    }
    let (_, _, b) = get("", "SFA/1.14.1 (sing-box 1.14.1)").await;
    assert!(serde_json::from_str::<Value>(&b).unwrap()["route"].is_object());
    // the link may say the form itself, and a browser that asks for one gets it
    let (_, _, b) = get("?format=singbox", "Mozilla/5.0").await;
    assert!(b.contains("auto_detect_interface"));
    let (s, _, _) = get("?format=exe", "v2rayNG/2").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (_, h, _) = get("", "v2rayNG/2.3.15").await;
    assert!(h["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/plain"));
    // run out: the V2Ray apps see why, with no server
    app.db
        .exec("UPDATE users SET expires_at=5 WHERE id=?1", &[&u.id])
        .unwrap();
    let (_, _, b) = get("", "v2rayNG/2.3.15").await;
    let text = String::from_utf8(crate::util::b64decode(b.trim()).unwrap()).unwrap();
    assert!(text.starts_with("vless://00000000") && text.lines().count() == 1);
    // … and an app that shows it by itself gets no entry that is no server
    let (_, _, b) = get("", "HiddifyNext/5").await;
    assert_eq!(b, "");
}

/// `MIHOMO=/path SINGBOX="1.10=/path 1.14=/path" cargo test real_apps -- --ignored`: the programs themselves say whether they
/// take the configs (Actions fetch them)
#[test]
#[ignore]
fn real_apps_take_every_config() {
    let dir = std::env::temp_dir().join(format!("kanki-forms-{}", crate::util::rand_token(8)));
    std::fs::create_dir_all(&dir).unwrap();
    let run = |bin: &str, args: &[&str]| {
        let o = std::process::Command::new(bin).args(args).output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        println!("{} {:?}\n{}", bin, args, text);
        assert!(o.status.success(), "{}", text);
        let l = text.to_lowercase();
        assert!(
            !l.contains("deprecated") && !l.contains("level=error"),
            "{}",
            text
        );
    };
    let (e, d) = (sample(), dir.to_string_lossy().to_string());
    for (n, off) in [("full", ""), ("empty", "Expired")] {
        let list: &[Entry] = if off.is_empty() { &e } else { &[] };
        let f = format!("{}/{}.yaml", d, n);
        std::fs::write(&f, clash::config(list, off)).unwrap();
        run(
            &std::env::var("MIHOMO").unwrap(),
            &["-t", "-d", &d, "-f", &f],
        );
        for x in std::env::var("SINGBOX").unwrap().split_whitespace() {
            let (v, bin) = x.split_once('=').unwrap();
            let v = singbox::version_of(&format!("sing-box {}.0", v));
            let f = format!("{}/{}-{}-{}.json", d, n, v.0, v.1);
            std::fs::write(&f, singbox::config(list, v).to_string()).unwrap();
            run(bin, &["check", "-c", &f]);
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
