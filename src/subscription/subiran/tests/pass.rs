use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const NAME: &str = "sub.example.test";

#[tokio::test]
async fn proxy_v2_carries_the_client_and_nothing_else_is_taken() {
    let a: std::net::SocketAddr = "203.0.113.9:51000".parse().unwrap();
    let b: std::net::SocketAddr = "198.51.100.2:2053".parse().unwrap();
    let mut h = proxy_v2(a, b);
    h.extend_from_slice(b"rest");
    let mut r = &h[..];
    assert_eq!(
        read_proxy_v2(&mut r).await.unwrap().to_string(),
        "203.0.113.9"
    );
    assert_eq!(r, b"rest", "only the header is read");
    let a6: std::net::SocketAddr = "[2001:db8::7]:1".parse().unwrap();
    let h6 = proxy_v2(a6, b);
    assert_eq!(
        read_proxy_v2(&mut &h6[..]).await.unwrap().to_string(),
        "2001:db8::7"
    );
    // v1 text, LOCAL, UDP, a too long body, a cut one: refused
    assert!(
        read_proxy_v2(&mut &b"PROXY TCP4 1.2.3.4 5.6.7.8 1 2\r\n"[..])
            .await
            .is_err()
    );
    let mut local = proxy_v2(a, b);
    local[12] = 0x20;
    assert!(read_proxy_v2(&mut &local[..]).await.is_err());
    let mut udp = proxy_v2(a, b);
    udp[13] = 0x12;
    assert!(read_proxy_v2(&mut &udp[..]).await.is_err());
    let mut long = proxy_v2(a, b);
    long[14] = 0xff;
    assert!(read_proxy_v2(&mut &long[..]).await.is_err());
    assert!(read_proxy_v2(&mut &proxy_v2(a, b)[..20]).await.is_err());
    assert!(
        ver_ge("3.72.0", PASS_FROM)
            && ver_ge("v3.80.1", PASS_FROM)
            && !ver_ge("3.71.9", PASS_FROM)
            && !ver_ge("", PASS_FROM)
    );
}

fn server_tls() -> (
    tokio_rustls::TlsAcceptor,
    rustls::pki_types::CertificateDer<'static>,
) {
    let ck = rcgen::generate_simple_self_signed(vec![NAME.to_string()]).unwrap();
    let cert = rustls::pki_types::CertificateDer::from(ck.cert.der().to_vec());
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
        ck.key_pair.serialize_der(),
    ));
    let mut c = rustls::ServerConfig::builder_with_provider(crate::util::tls_provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.clone()], key)
        .unwrap();
    c.alpn_protocols = vec![b"http/1.1".to_vec()];
    (tokio_rustls::TlsAcceptor::from(Arc::new(c)), cert)
}

fn client(cert: rustls::pki_types::CertificateDer<'static>) -> tokio_rustls::TlsConnector {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert).unwrap();
    let c = rustls::ClientConfig::builder_with_provider(crate::util::tls_provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    tokio_rustls::TlsConnector::from(Arc::new(c))
}

/// 3.77.1: the app API's POST goes through the relay with its body, byte for byte, and the panel's answer comes back;
/// a body that never arrives gets 400, never a request to the panel
#[tokio::test]
async fn the_relay_passes_an_app_post_with_its_body() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let up = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = up.local_addr().unwrap().to_string();
    let panel = tokio::spawn(async move {
        let (mut s, _) = up.accept().await.unwrap();
        let mut got = Vec::new();
        let mut b = [0u8; 4096];
        loop {
            let n = s.read(&mut b).await.unwrap();
            got.extend_from_slice(&b[..n]);
            let t = String::from_utf8_lossy(&got).to_string();
            if t.contains("\r\n\r\n") && t.ends_with("}") || n == 0 {
                break;
            }
        }
        s.write_all(
            b"HTTP/1.1 409 Conflict\r\nContent-Length: 28\r\n\r\n{\"error\":\"already_claimed\"}",
        )
        .await
        .unwrap();
        String::from_utf8(got).unwrap()
    });
    let (mut client, server) = tokio::io::duplex(1 << 16);
    let relay_task = tokio::spawn(super::relay(
        server,
        "198.51.100.9".into(),
        Box::leak(addr.into_boxed_str()),
        "",
    ));
    let body = r#"{"device_id":"abcdefghijklmnop0123"}"#;
    // the head and only half the body first, the rest a moment later
    client.write_all(format!("POST /tg/api/trial HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", body.len(), &body[..10]).as_bytes()).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    client.write_all(&body.as_bytes()[10..]).await.unwrap();
    let mut ans = Vec::new();
    client.read_to_end(&mut ans).await.unwrap();
    let seen = panel.await.unwrap();
    assert!(
        seen.starts_with("POST /tg/api/trial HTTP/1.1\r\n") && seen.ends_with(body),
        "{}",
        seen
    );
    assert!(
        seen.contains("X-Forwarded-For: 198.51.100.9\r\n")
            && seen.contains(&format!("Content-Length: {}\r\n", body.len()))
    );
    assert!(String::from_utf8_lossy(&ans).starts_with("HTTP/1.1 409"));
    let _ = relay_task.await;
    // a body that is never sent: 400 from the relay itself
    let (mut c2, s2) = tokio::io::duplex(1 << 16);
    let t2 = tokio::spawn(super::relay(s2, "198.51.100.9".into(), "127.0.0.1:9", ""));
    c2.write_all(b"POST /tg/api/trial HTTP/1.1\r\nContent-Length: 30\r\n\r\nshort")
        .await
        .unwrap();
    c2.shutdown().await.unwrap();
    let mut a2 = Vec::new();
    c2.read_to_end(&mut a2).await.unwrap();
    assert!(String::from_utf8_lossy(&a2).starts_with("HTTP/1.1 400"));
    let _ = t2.await;
}

/// A phone that loses its network ends TLS without close_notify: ordinary, never a line in the log
#[tokio::test]
async fn a_client_that_vanishes_is_no_fault() {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let (acc, cert) = server_tls();
    let served = |l: tokio::net::TcpListener, acc: tokio_rustls::TlsAcceptor| async move {
        let (tcp, _) = l.accept().await.unwrap();
        super::relay::handle(tcp, "198.51.100.9".into(), acc, "127.0.0.1:9", "").await
    };
    let relay = tokio::spawn(served(l, acc.clone()));
    let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    let name = rustls::pki_types::ServerName::try_from(NAME).unwrap();
    let mut tls = client(cert).connect(name, tcp).await.unwrap();
    // half a request, then the socket closes with no goodbye
    tls.write_all(b"GET /sub/x HTTP/1.1\r\n").await.unwrap();
    tls.flush().await.unwrap();
    drop(tls);
    assert_eq!(relay.await.unwrap(), Err(HUNG_UP.to_string()));
    // gone before the handshake ended
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let relay = tokio::spawn(served(l, acc));
    drop(tokio::net::TcpStream::connect(addr).await.unwrap());
    assert_eq!(relay.await.unwrap(), Err(HUNG_UP.to_string()));
}

/// The Iran relay in passthrough: the panel opens TLS, the relay passes only encrypted bytes after the PROXY
/// header (no code, no header, no path readable there), a wrong server name or a missing PROXY header gets nothing
#[tokio::test]
async fn the_iran_relay_passes_tls_untouched_and_the_panel_answers() {
    // the panel's web listener
    let web = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let web_port = web.local_addr().unwrap().port();
    let app = crate::test_app_env(&[("PANEL_PORT", &web_port.to_string())]);
    let router = crate::api::master_router(app.clone());
    tokio::spawn(async move {
        let _ = axum::serve(
            web,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    save(
        &app,
        &SubIran {
            server: "ir1".into(),
            domain: NAME.into(),
            port: 2053,
            token: "relay-tunnel-token-0123456789".into(),
            ..Default::default()
        },
    );
    let u = app
        .db
        .create_user("passuser", 0.0, 0, 1, "wg", "", "", 0)
        .unwrap();
    // the panel's TLS listener for the relay
    let (acc, cert) = server_tls();
    let ptls = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ptls_addr = ptls.local_addr().unwrap().to_string();
    let a2 = app.clone();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = ptls.accept().await else {
                break;
            };
            let (app, acc) = (a2.clone(), acc.clone());
            tokio::spawn(async move {
                let _ = panel_tls_one(app, tcp, acc).await;
            });
        }
    });
    // what goes through the hidden tunnel, recorded on its way (the Iran side of the tunnel)
    let seen = Arc::new(Mutex::new(Vec::<u8>::new()));
    let tap = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tap_addr = tap.local_addr().unwrap().to_string();
    let (seen2, up) = (seen.clone(), ptls_addr.clone());
    tokio::spawn(async move {
        loop {
            let Ok((mut c, _)) = tap.accept().await else {
                break;
            };
            let (seen, up) = (seen2.clone(), up.clone());
            tokio::spawn(async move {
                let mut p = tokio::net::TcpStream::connect(&up).await.unwrap();
                let (mut cr, mut cw) = c.split();
                let (mut pr, mut pw) = p.split();
                let to = async {
                    let mut b = [0u8; 4096];
                    loop {
                        let n = cr.read(&mut b).await.unwrap_or(0);
                        if n == 0 {
                            let _ = pw.shutdown().await;
                            break;
                        }
                        seen.lock().unwrap().extend_from_slice(&b[..n]);
                        if pw.write_all(&b[..n]).await.is_err() {
                            break;
                        }
                    }
                };
                let back = tokio::io::copy(&mut pr, &mut cw);
                let _ = tokio::join!(to, back);
            });
        }
    });
    // the Iran server's listener
    let iran = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let iran_addr = iran.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = iran.accept().await else {
                break;
            };
            let up = tap_addr.clone();
            tokio::spawn(async move {
                let _ = pass_one(tcp, NAME, &up).await;
            });
        }
    });
    let conn = client(cert);
    let ask = |name: &'static str, req: String| {
        let conn = conn.clone();
        async move {
            let tcp = tokio::net::TcpStream::connect(iran_addr).await.unwrap();
            let sn = rustls::pki_types::ServerName::try_from(name).unwrap();
            let mut t = match conn.connect(sn, tcp).await {
                Ok(t) => t,
                Err(_) => return String::new(),
            };
            t.write_all(req.as_bytes()).await.unwrap();
            let mut out = Vec::new();
            let _ = t.read_to_end(&mut out).await;
            String::from_utf8_lossy(&out).to_string()
        }
    };
    let code = u.sub_code();
    let ans = ask(NAME, format!("GET /sub/me HTTP/1.1\r\nHost: {NAME}:2053\r\nUser-Agent: KankiVPN-Android\r\nX-Kanki-Sub: {code}\r\nCookie: secret-cookie\r\n\r\n")).await;
    assert!(
        ans.starts_with("HTTP/1.1 200"),
        "{}",
        &ans[..ans.len().min(200)]
    );
    // the tunnel carried a PROXY header and TLS only: no code, no path, no cookie
    let raw = seen.lock().unwrap().clone();
    assert!(
        raw.starts_with(b"\r\n\r\n\0\r\nQUIT\n"),
        "the PROXY header first"
    );
    let text = String::from_utf8_lossy(&raw);
    assert!(
        !text.contains(&u.code)
            && !text.contains("/sub/me")
            && !text.contains("secret-cookie")
            && !text.contains("X-Kanki-Sub")
    );
    // admin paths still never pass (the panel filters after it opened TLS)
    let admin = ask(NAME, "GET /api/users HTTP/1.1\r\nHost: r\r\n\r\n".into()).await;
    assert!(
        admin.starts_with("HTTP/1.1 404"),
        "{}",
        &admin[..admin.len().min(80)]
    );
    // another server name: the relay drops it before anything reaches the panel
    seen.lock().unwrap().clear();
    assert_eq!(
        ask("other.example.test", "GET /sub/me HTTP/1.1\r\n\r\n".into()).await,
        ""
    );
    assert!(seen.lock().unwrap().is_empty());
    // straight to the panel's TLS listener without a PROXY header: nothing
    let mut raw = tokio::net::TcpStream::connect(&ptls_addr).await.unwrap();
    raw.write_all(b"\x16\x03\x01\x00\x05hello-not-a-proxy-header")
        .await
        .unwrap();
    let mut b = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(8), raw.read_to_end(&mut b)).await;
    assert!(b.is_empty());
}

/// The relay's port 80 passes only Let's Encrypt's challenge path on, exactly, to the panel
#[tokio::test]
async fn only_acme_challenges_pass_port_80() {
    let up = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_addr = up.local_addr().unwrap().to_string();
    let got = Arc::new(Mutex::new(String::new()));
    let g2 = got.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut c, _)) = up.accept().await else {
                break;
            };
            let mut b = [0u8; 2048];
            let n = c.read(&mut b).await.unwrap_or(0);
            *g2.lock().unwrap() = String::from_utf8_lossy(&b[..n]).to_string();
            let _ = c
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nkey")
                .await;
        }
    });
    let ask = |req: &'static str| {
        let up = up_addr.clone();
        async move {
            let (mut cli, srv) = tokio::io::duplex(1 << 16);
            let t = tokio::spawn(async move { acme_one(srv, NAME, &up).await });
            cli.write_all(req.as_bytes()).await.unwrap();
            let mut out = Vec::new();
            cli.read_to_end(&mut out).await.unwrap();
            let _ = t.await;
            String::from_utf8_lossy(&out).to_string()
        }
    };
    let ok =
        ask("GET /.well-known/acme-challenge/AbC_d-9 HTTP/1.1\r\nHost: x\r\nCookie: c\r\n\r\n")
            .await;
    assert!(ok.ends_with("key"), "{}", ok);
    let sent = got.lock().unwrap().clone();
    assert!(
        sent.starts_with(
            "GET /.well-known/acme-challenge/AbC_d-9 HTTP/1.1\r\nHost: sub.example.test\r\n"
        ) && !sent.contains("Cookie"),
        "{}",
        sent
    );
    got.lock().unwrap().clear();
    for bad in [
        "GET /sub/kanki-1-123 HTTP/1.1\r\n\r\n",
        "GET /.well-known/acme-challenge/../x HTTP/1.1\r\n\r\n",
        "POST /.well-known/acme-challenge/a HTTP/1.1\r\n\r\n",
        "GET /.well-known/acme-challenge/ HTTP/1.1\r\n\r\n",
    ] {
        assert!(ask(bad).await.starts_with("HTTP/1.1 404"), "{}", bad);
    }
    assert!(
        got.lock().unwrap().is_empty(),
        "nothing else reached the panel"
    );
}

#[test]
fn the_server_name_is_read_from_a_real_client_hello() {
    let (_, cert) = server_tls();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert).unwrap();
    let cfg = rustls::ClientConfig::builder_with_provider(crate::util::tls_provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let mut c = rustls::ClientConnection::new(
        Arc::new(cfg),
        rustls::pki_types::ServerName::try_from(NAME).unwrap(),
    )
    .unwrap();
    let mut hello = Vec::new();
    c.write_tls(&mut hello).unwrap();
    use crate::sni::{client_hello_sni, Hello};
    assert!(matches!(client_hello_sni(&hello), Hello::Name(n) if n == NAME));
    assert!(matches!(client_hello_sni(&hello[..20]), Hello::More));
    assert!(matches!(
        client_hello_sni(b"GET / HTTP/1.1\r\n"),
        Hello::Bad
    ));
}
