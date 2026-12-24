//! The names of the V2Ray configs in the subscription: by country, the straight ones first, the tunnel's numbered on
use super::*;
use tower::ServiceExt;

fn server(id: &str, node: &str, addr: &str) -> crate::agents::TServer {
    crate::agents::TServer {
        id: id.into(),
        name: id.to_uppercase(),
        node: node.into(),
        addr: addr.into(),
        ..Default::default()
    }
}

fn inbound(id: &str, server: &str, protocol: &str, port: u16) -> crate::xray::panel::Inbound {
    crate::xray::panel::Inbound {
        id: id.into(),
        server: server.into(),
        enabled: true,
        protocol: protocol.into(),
        port,
        network: "tcp".into(),
        security: "none".into(),
        ..Default::default()
    }
}

async fn get(app: &std::sync::Arc<crate::App>, uri: &str) -> String {
    let req = axum::http::Request::builder()
        .uri(uri)
        .header("x-forwarded-for", "203.0.113.73")
        .body(axum::body::Body::empty())
        .unwrap();
    let res = crate::api::master_router(app.clone())
        .oneshot(req)
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK, "{}", uri);
    let b = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    String::from_utf8(b.to_vec()).unwrap()
}

/// Two servers in Sweden and one in Germany, Xray and Hysteria2, a tunnel from Iran to one of the Swedish ones:
/// what a V2Ray app reads from the account's link
#[tokio::test]
async fn straight_configs_first_then_the_tunnel_ones_numbered_on() {
    let app = crate::test_app();
    let hy2 = json!({ "hy2_port": "8443" }).to_string();
    for (id, ip) in [("n1", "5.5.5.1"), ("n2", "5.5.5.2"), ("n3", "5.5.5.3")] {
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online) VALUES(?1,?1,?2,?3,'tok','custom',?4,1)", &[&id, &format!("https://{}:2096", ip), &ip, &hy2]).unwrap();
    }
    let geo = |ip: &str, cc: &str| json!({ "ip": ip, "cc": cc, "city": "", "ts": now() });
    app.db.set(
        "exit_geo",
        &json!({
            "n1": geo("5.5.5.1", "SE"), "xray:s1": geo("5.5.5.1", "SE"),
            "n2": geo("5.5.5.2", "SE"),
            "n3": geo("5.5.5.3", "DE"), "xray:s3": geo("5.5.5.3", "DE"),
        })
        .to_string(),
    );
    crate::agents::save_servers(
        &app,
        &[
            server("ir", "", "ir.example.com"),
            server("s1", "n1", "5.5.5.1"),
            server("s2", "n2", "5.5.5.2"),
            server("s3", "n3", "5.5.5.3"),
        ],
    );
    let xs = |id: &str, ip: &str| crate::xray::panel::XServer {
        server: id.into(),
        address: ip.into(),
        ..Default::default()
    };
    let x = crate::xray::panel::XraySettings {
        on: true,
        servers: vec![xs("s1", "5.5.5.1"), xs("s3", "5.5.5.3")],
        inbounds: vec![
            inbound("a", "s1", "vless", 443),
            inbound("b", "s1", "vmess", 2083),
            inbound("c", "s3", "trojan", 443),
        ],
        ..Default::default()
    };
    app.db.set("xray_cfg", &serde_json::to_string(&x).unwrap());
    crate::tunnelapi::test_set(vec![crate::tunnelapi::Tunnel {
        id: "t".into(),
        entry: "ir".into(),
        exit: "s1".into(),
        enabled: true,
        carries: crate::tunnelapi::Carries {
            tcp: vec![(9001, 443), (9002, 2083)],
            udp: vec![(9003, 8443)],
        },
        ..Default::default()
    }]);
    let u = app
        .db
        .create_user("sara", 0.0, 30, 1, "hy2,xray", "", "", 0)
        .unwrap();

    let read = |links: Vec<String>| -> Vec<(String, String)> {
        links
            .iter()
            .map(|l| crate::xray::panel::read_link(l).unwrap())
            .map(|l| {
                (
                    l.name.clone(),
                    format!("{} {}:{}", l.scheme, l.host, l.port),
                )
            })
            .collect()
    };
    let want = [
        ("🇸🇪 Sweden · 1", "vless 5.5.5.1:443"),
        ("🇸🇪 Sweden · 2", "vmess 5.5.5.1:2083"),
        ("🇸🇪 Sweden · 3", "hysteria2 5.5.5.1:8443"),
        ("🇸🇪 Sweden · 4", "hysteria2 5.5.5.2:8443"),
        ("🇸🇪 Sweden · 5 (🇮🇷 Tunnel)", "vless ir.example.com:9001"),
        ("🇸🇪 Sweden · 6 (🇮🇷 Tunnel)", "vmess ir.example.com:9002"),
        ("🇸🇪 Sweden · 7 (🇮🇷 Tunnel)", "hysteria2 ir.example.com:9003"),
        ("🇩🇪 Germany · 1", "trojan 5.5.5.3:443"),
        ("🇩🇪 Germany · 2", "hysteria2 5.5.5.3:8443"),
    ]
    .map(|(n, l)| (n.to_string(), l.to_string()));
    // the link itself, as an app opens it
    let text = get(&app, &format!("/sub/{}?format=plain", u.sub_code())).await;
    let servers: Vec<String> = text
        .lines()
        .filter(|l| l.contains("5.5.5.") || l.contains("ir.example.com") || l.starts_with("vmess"))
        .map(str::to_string)
        .collect();
    assert_eq!(read(servers), want);
    // one config has one name wherever it is read: its own address, the app's data, the page
    let own = format!(
        "/api/config/{}/hysteria2?sub={}&node=n1@tunnel",
        u.id,
        u.sub_code()
    );
    assert_eq!(read(vec![get(&app, &own).await])[0], want[6]);
    let data = super::sub_data(&app, &u);
    let entry = |id: &str| {
        let n = data["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == id);
        n.unwrap()["hy2"].as_str().unwrap().to_string()
    };
    assert_eq!(
        read(vec![entry("n1"), entry("n1@tunnel")]),
        [want[2].clone(), want[6].clone()]
    );
    let page: Vec<Value> = super::web_data(&app, &u)["v2"].as_array().unwrap().clone();
    assert_eq!(
        page.iter()
            .map(|x| x["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        want.iter().map(|x| x.0.as_str()).collect::<Vec<_>>()
    );
    // and its parts, for the page to say them in Persian: the country, its number, its way, its port (a VMess link has
    // none to read)
    let part = |i: usize| {
        let x = &page[i];
        json!([x["flag"], x["fa"], x["n"], x["via"], x["port"]])
    };
    assert_eq!(part(3), json!(["🇸🇪", "سوئد", 4, "direct", 8443]));
    assert_eq!(part(5), json!(["🇸🇪", "سوئد", 6, "tunnel", 0]));
    assert_eq!(part(6), json!(["🇸🇪", "سوئد", 7, "tunnel", 9003]));
    assert_eq!(part(8), json!(["🇩🇪", "آلمان", 2, "direct", 8443]));
    // the tunnel goes: the straight ones keep their names
    crate::tunnelapi::test_set(vec![]);
    let left: Vec<_> = want
        .iter()
        .filter(|x| !x.0.contains("Tunnel"))
        .cloned()
        .collect();
    assert_eq!(read(super::v2_links(&app, &u)), left);
}
