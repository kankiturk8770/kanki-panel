//! TLS passed through as it comes: the certificate stays on the panel, the Iran server sees no request
use super::*;

/// the first agent version that relays TLS untouched and Let's Encrypt's port 80
pub const PASS_FROM: &str = "3.72.0";

/// on the Iran server: the hidden tunnel's local port that leads to the panel's TLS listener
pub(super) const LOCAL_TLS_PORT: u16 = 10856;

/// on the panel: its TLS listener for the relay (loopback, reached only through the hidden tunnel)
pub const PANEL_TLS_PORT: u16 = 10857;

/// a.b.c >= b.b.c (a missing or odd part is 0)
pub(super) fn ver_ge(a: &str, b: &str) -> bool {
    let p = |v: &str| {
        v.trim_start_matches('v')
            .split(['.', '-'])
            .take(3)
            .map(|x| x.parse::<u64>().unwrap_or(0))
            .collect::<Vec<_>>()
    };
    p(a) >= p(b)
}

/// Does the Iran server's agent relay TLS untouched (reported version `PASS_FROM` or later)?
pub(super) fn agent_passes(sid: &str) -> bool {
    crate::agents::agent_state(sid)
        .map(|x| ver_ge(&x.1, PASS_FROM))
        .unwrap_or(false)
}

/// The panel's own certificate of the subscription domain exists and has more than 3 days left
pub(super) fn panel_cert_ok(domain: &str) -> bool {
    crate::certbot::have(domain)
        && crate::certbot::not_after(domain)
            .map(|e| e > crate::util::now() + 3 * 86400)
            .unwrap_or(false)
}

/// The mode of the relay: "passthrough", "acme" (the agent relays port 80 while the panel takes its certificate) or
/// "terminate" (the HMAC termination of 3.69, for an older agent)
pub fn mode(s: &SubIran) -> &'static str {
    if !on(s) || !agent_passes(&s.server) {
        "terminate"
    } else if panel_cert_ok(&s.domain) {
        "passthrough"
    } else {
        "acme"
    }
}

/// PROXY protocol v2 header: PROXY command, TCP over IPv4 or IPv6, `src` -> `dst`
pub fn proxy_v2(src: std::net::SocketAddr, dst: std::net::SocketAddr) -> Vec<u8> {
    let mut v = b"\r\n\r\n\0\r\nQUIT\n".to_vec();
    v.push(0x21);
    match (src, dst) {
        (std::net::SocketAddr::V4(a), std::net::SocketAddr::V4(b)) => {
            v.push(0x11);
            v.extend_from_slice(&12u16.to_be_bytes());
            v.extend_from_slice(&a.ip().octets());
            v.extend_from_slice(&b.ip().octets());
            v.extend_from_slice(&a.port().to_be_bytes());
            v.extend_from_slice(&b.port().to_be_bytes());
        }
        _ => {
            let six = |x: std::net::SocketAddr| match x {
                std::net::SocketAddr::V4(a) => a.ip().to_ipv6_mapped(),
                std::net::SocketAddr::V6(a) => *a.ip(),
            };
            v.push(0x21);
            v.extend_from_slice(&36u16.to_be_bytes());
            v.extend_from_slice(&six(src).octets());
            v.extend_from_slice(&six(dst).octets());
            v.extend_from_slice(&src.port().to_be_bytes());
            v.extend_from_slice(&dst.port().to_be_bytes());
        }
    }
    v
}

/// Reads a PROXY protocol v2 header and gives the client's address (an IPv4-mapped IPv6 address as IPv4). Only the
/// PROXY command over TCP is taken: LOCAL, UDP, UNIX, v1 text or anything malformed is an error (the connection drops).
pub async fn read_proxy_v2<R: tokio::io::AsyncRead + Unpin>(
    r: &mut R,
) -> Result<std::net::IpAddr, String> {
    let mut h = [0u8; 16];
    r.read_exact(&mut h).await.map_err(|e| e.to_string())?;
    if &h[..12] != b"\r\n\r\n\0\r\nQUIT\n" || h[12] != 0x21 {
        return Err("not a PROXY v2 header".into());
    }
    let len = u16::from_be_bytes([h[14], h[15]]) as usize;
    if len > 216 {
        return Err("PROXY header too long".into());
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await.map_err(|e| e.to_string())?;
    match h[13] {
        0x11 if len >= 12 => Ok(std::net::IpAddr::from([body[0], body[1], body[2], body[3]])),
        0x21 if len >= 36 => {
            let mut a = [0u8; 16];
            a.copy_from_slice(&body[..16]);
            let ip = std::net::Ipv6Addr::from(a);
            Ok(ip
                .to_ipv4_mapped()
                .map(std::net::IpAddr::V4)
                .unwrap_or(std::net::IpAddr::V6(ip)))
        }
        _ => Err("PROXY header: only TCP over IPv4 / IPv6".into()),
    }
}

/// How long a client may take to send its whole ClientHello
pub(super) const HELLO_WAIT: Duration = Duration::from_secs(10);

/// The ClientHello bytes and the server name it asks for: a hello over several records, at most one full record,
/// within `HELLO_WAIT`. None = not TLS, broken, too big or too slow.
pub(super) async fn read_hello(s: &mut tokio::net::TcpStream) -> Option<(Vec<u8>, String)> {
    use crate::sni::{client_hello_sni, Hello, MAX_HELLO};
    let mut buf = Vec::with_capacity(2048);
    let f = async {
        let mut tmp = [0u8; 4096];
        loop {
            let n = s.read(&mut tmp).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&tmp[..n]);
            match client_hello_sni(&buf) {
                Hello::Name(name) => return Some(name),
                Hello::More if buf.len() < MAX_HELLO => continue,
                _ => return None,
            }
        }
    };
    let name = tokio::time::timeout(HELLO_WAIT, f).await.ok()??;
    Some((buf, name))
}

/// One client on the Iran server in passthrough mode: its ClientHello must name the subscription domain; then the
/// PROXY header and every byte go to the panel's TLS listener, and back, untouched (never decrypted here).
pub(crate) async fn pass_one(
    mut tcp: tokio::net::TcpStream,
    domain: &str,
    upstream: &str,
) -> Result<(), String> {
    let peer = tcp.peer_addr().map_err(|e| e.to_string())?;
    let local = tcp.local_addr().map_err(|e| e.to_string())?;
    let Some((hello, name)) = read_hello(&mut tcp).await else {
        return Err(HUNG_UP.into());
    };
    if name != domain.trim().to_ascii_lowercase() {
        return Err("another server name".into());
    }
    let mut up = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::net::TcpStream::connect(upstream),
    )
    .await
    .map_err(|_| "panel timeout")?
    .map_err(|e| e.to_string())?;
    let mut first = proxy_v2(peer, local);
    first.extend_from_slice(&hello);
    write_in_time(&mut up, &first).await?;
    match tokio::time::timeout(ANSWER_MAX, splice(&mut tcp, &mut up)).await {
        Ok(r) => r,
        Err(_) => Err("connection took too long".into()),
    }
}

/// Both directions of two connections, until both ended; nothing moving either way for `IDLE_MAX` ends it (a
/// client that opens and goes silent cannot hold a slot), and each write must be taken within `WRITE_MAX`
pub(super) async fn splice(
    a: &mut tokio::net::TcpStream,
    b: &mut tokio::net::TcpStream,
) -> Result<(), String> {
    let (mut ar, mut aw) = a.split();
    let (mut br, mut bw) = b.split();
    let (mut x, mut y) = (vec![0u8; 16 << 10], vec![0u8; 16 << 10]);
    let (mut a_open, mut b_open) = (true, true);
    while a_open || b_open {
        tokio::select! {
            r = ar.read(&mut x), if a_open => match r.map_err(|e| e.to_string())? {
                0 => {
                    a_open = false;
                    end_write(&mut bw).await?;
                }
                n => write_in_time(&mut bw, &x[..n]).await?,
            },
            r = br.read(&mut y), if b_open => match r.map_err(|e| e.to_string())? {
                0 => {
                    b_open = false;
                    end_write(&mut aw).await?;
                }
                n => write_in_time(&mut aw, &y[..n]).await?,
            },
            _ = tokio::time::sleep(IDLE_MAX) => return Err("the connection went silent".into()),
        }
    }
    Ok(())
}

/// Ends the sending side (the other end already closed it is not an error)
pub(super) async fn end_write<W: tokio::io::AsyncWrite + Unpin>(w: &mut W) -> Result<(), String> {
    match tokio::time::timeout(WRITE_MAX, w.shutdown()).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotConnected => Ok(()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("the other side did not take the end".into()),
    }
}

/// Let's Encrypt on the Iran server's port 80: only `GET /.well-known/acme-challenge/<token>` goes on to the panel
/// (plain HTTP through the hidden tunnel; the panel answers from its webroot); anything else gets 404
pub(crate) async fn acme_one<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    mut c: S,
    domain: &str,
    upstream: &str,
) -> Result<(), String> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let read = tokio::time::timeout(Duration::from_secs(5), async {
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            if buf.len() > 4096 {
                return Err("head too big".to_string());
            }
            let n = c.read(&mut tmp).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("closed".to_string());
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        Ok(())
    })
    .await;
    let token = match read {
        Ok(Ok(())) => std::str::from_utf8(&buf).ok().and_then(|h| {
            let mut f = h.lines().next()?.split(' ');
            let (m, t) = (f.next()?, f.next()?);
            let tok = t.strip_prefix("/.well-known/acme-challenge/")?;
            (m == "GET"
                && !tok.is_empty()
                && tok.len() <= 128
                && tok
                    .bytes()
                    .all(|x| x.is_ascii_alphanumeric() || x == b'-' || x == b'_'))
            .then(|| tok.to_string())
        }),
        _ => None,
    };
    let Some(tok) = token else {
        return refuse(&mut c, "404 Not Found").await;
    };
    let mut up = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::net::TcpStream::connect(upstream),
    )
    .await
    .map_err(|_| "panel timeout")?
    .map_err(|e| e.to_string())?;
    write_in_time(
        &mut up,
        format!(
            "GET /.well-known/acme-challenge/{} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            tok, domain
        )
        .as_bytes(),
    )
    .await?;
    let mut ans = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(10),
        (&mut up).take(65536).read_to_end(&mut ans),
    )
    .await
    .map_err(|_| "panel silent")?
    .map_err(|e| e.to_string())?;
    write_in_time(&mut c, &ans).await?;
    end_write(&mut c).await
}

/// The relay's port 80 for Let's Encrypt (agent): runs while the panel wants it; an error (port 80 taken) is reported
pub(super) async fn acme_serve(domain: String, upstream: String, status: Arc<Mutex<Value>>) {
    // port 80 may be held for a while (certbot's own check, a web server being stopped): tried again each 30 s
    let l = loop {
        match tokio::net::TcpListener::bind(("0.0.0.0", 80)).await {
            Ok(l) => break l,
            Err(e) => {
                if let Value::Object(o) = &mut *status.lock().unwrap_or_else(|e| e.into_inner()) {
                    o.insert("acme".into(), json!(format!("port 80: {}", e)));
                }
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        }
    };
    if let Err(e) = tokio::task::spawn_blocking(|| {
        crate::fw::sync("subsrv-acme", vec![crate::fw::rule(80, false)])
    })
    .await
    {
        eprintln!("subscription: firewall: {}", e);
    }
    if let Value::Object(o) = &mut *status.lock().unwrap_or_else(|e| e.into_inner()) {
        o.insert("acme".into(), json!("on"));
    }
    let busy = Arc::new(tokio::sync::Semaphore::new(64));
    loop {
        let c = match l.accept().await {
            Ok((c, _)) => c,
            Err(e) => {
                accept_failed("subscription: port 80", &e).await;
                continue;
            }
        };
        let Ok(permit) = busy.clone().try_acquire_owned() else {
            continue;
        };
        let (d, u) = (domain.clone(), upstream.clone());
        tokio::spawn(async move {
            if let Err(e) = acme_one(c, &d, &u).await {
                eprintln!("subscription: port 80: {}", e);
            }
            drop(permit);
        });
    }
}

/// The agent in passthrough mode: no certificate here, the encrypted connections go to the panel
pub(super) async fn serve_pass(c: SubCfg, status: Arc<Mutex<Value>>) {
    // the certificate this server took before is not needed (or renewed) any more
    let d = c.domain.clone();
    if let Err(e) = tokio::task::spawn_blocking(move || crate::certbot::forget(&d, SSL_USER)).await
    {
        eprintln!("subscription: {}", e);
    }
    loop {
        let l = match tokio::net::TcpListener::bind(("0.0.0.0", c.port)).await {
            Ok(l) => l,
            Err(e) => {
                *status.lock().unwrap_or_else(|e| e.into_inner()) = json!({ "active": false, "ssl": true, "mode": "passthrough", "domain": c.domain, "port": c.port, "error": format!("port {}: {}", c.port, e) });
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            }
        };
        let port = c.port;
        if let Err(e) = tokio::task::spawn_blocking(move || {
            crate::fw::sync("subsrv", vec![crate::fw::rule(port, false)])
        })
        .await
        {
            eprintln!("subscription: firewall: {}", e);
        }
        *status.lock().unwrap_or_else(|e| e.into_inner()) = json!({ "active": true, "ssl": true, "mode": "passthrough", "domain": c.domain, "port": c.port, "error": "" });
        let busy = Arc::new(tokio::sync::Semaphore::new(1024));
        loop {
            let tcp = match l.accept().await {
                Ok((t, _)) => t,
                Err(e) => {
                    accept_failed("subscription", &e).await;
                    continue;
                }
            };
            let Ok(permit) = busy.clone().try_acquire_owned() else {
                continue;
            };
            let (d, up) = (c.domain.clone(), c.passthrough.clone());
            tokio::spawn(async move {
                if let Err(e) = pass_one(tcp, &d, &up).await {
                    if e != HUNG_UP && e != "another server name" {
                        eprintln!("subscription: {}", e);
                    }
                }
                drop(permit);
            });
        }
    }
}

/// The panel's TLS listener for the relay: only from this machine (the hidden tunnel delivers here), a PROXY v2 header
/// first (5 s), then TLS with the panel's certificate of the subscription domain, then the request like any relayed one
pub(super) async fn panel_tls_one(
    app: Arc<App>,
    tcp: tokio::net::TcpStream,
    acc: tokio_rustls::TlsAcceptor,
) -> Result<(), String> {
    let peer = tcp.peer_addr().map_err(|e| e.to_string())?;
    let (host, port) = panel_target(&app);
    // the pinned allowlist: only the local end of the authenticated hidden tunnel reaches this port
    let allowed = peer.ip().is_loopback()
        || host
            .parse::<std::net::IpAddr>()
            .map(|h| h == peer.ip())
            .unwrap_or(false);
    if !allowed {
        return Err(format!("{} is not the relay's tunnel", peer.ip()));
    }
    let mut tcp = tcp;
    let client = tokio::time::timeout(Duration::from_secs(5), read_proxy_v2(&mut tcp))
        .await
        .map_err(|_| "PROXY header timeout")??;
    let tls = tokio::time::timeout(Duration::from_secs(10), acc.accept(tcp))
        .await
        .map_err(|_| "tls timeout")?
        .map_err(|e| e.to_string())?;
    let key = relay_key(&settings(&app));
    relay(
        tls,
        client.to_string(),
        &crate::util::host_port(&host, port),
        &key,
    )
    .await
}

/// Rings when the relay's server was deleted: its certificate and its listener go now, not with the next look
pub(super) fn relay_gone() -> &'static tokio::sync::Notify {
    static N: OnceLock<tokio::sync::Notify> = OnceLock::new();
    N.get_or_init(tokio::sync::Notify::new)
}

/// Runs on the panel: takes the certificate of the subscription domain through the relay's port 80, and listens for
/// the relay's encrypted connections while the relay is in passthrough (or about to be). Checked every minute.
pub async fn panel_loop(app: Arc<App>) {
    let acc: Arc<std::sync::RwLock<Option<tokio_rustls::TlsAcceptor>>> =
        Arc::new(std::sync::RwLock::new(None));
    let mut listening: Option<tokio::task::JoinHandle<()>> = None;
    let mut stamp: Option<(String, Option<std::time::SystemTime>)> = None;
    let mut tick = tokio::time::interval(Duration::from_secs(60));
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = relay_gone().notified() => {}
        }
        // the panel is moving to another server: no certificate is taken here meanwhile
        if crate::migrate::frozen() {
            continue;
        }
        let s = match read(&app) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("subscription relay: left as it is: {}", e);
                continue;
            }
        };
        let m = mode(&s);
        // the link moved to another domain, or it is off (its server was deleted): the panel's certificate of the old
        // domain goes. It was renewed for ever, and each time failed and said so
        let keep = if on(&s) {
            s.domain.clone()
        } else {
            String::new()
        };
        if let Err(e) =
            tokio::task::spawn_blocking(move || crate::certbot::forget_relayed(SSL_USER, &keep))
                .await
        {
            eprintln!("subscription relay: the old certificate: {}", e);
        }
        if m == "terminate" {
            if let Some(t) = listening.take() {
                t.abort();
            }
            continue;
        }
        if !panel_cert_ok(&s.domain) {
            let d = s.domain.clone();
            match tokio::task::spawn_blocking(move || crate::certbot::ensure_webroot(&d, SSL_USER))
                .await
            {
                Ok(Ok(())) => {}
                Ok(Err(e)) => eprintln!("subscription relay: {}", e),
                Err(e) => eprintln!("subscription relay: {}", e),
            }
        }
        if !crate::certbot::have(&s.domain) {
            continue;
        }
        // a new or renewed certificate: new connections get it
        let now = cert_stamp(&s.domain);
        if stamp.as_ref() != Some(&(s.domain.clone(), now)) {
            match acceptor(&s.domain) {
                Ok(a) => {
                    *acc.write().unwrap_or_else(|e| e.into_inner()) = Some(a);
                    stamp = Some((s.domain.clone(), now));
                }
                Err(e) => {
                    eprintln!("subscription relay: {}", e);
                    continue;
                }
            }
        }
        if listening.as_ref().map(|t| t.is_finished()).unwrap_or(true) {
            let (host, _) = panel_target(&app);
            let l = match tokio::net::TcpListener::bind((host.as_str(), PANEL_TLS_PORT)).await {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("subscription relay: {}:{}: {}", host, PANEL_TLS_PORT, e);
                    continue;
                }
            };
            let (a2, acc2) = (app.clone(), acc.clone());
            listening = Some(tokio::spawn(async move {
                let busy = Arc::new(tokio::sync::Semaphore::new(1024));
                loop {
                    let tcp = match l.accept().await {
                        Ok((t, _)) => t,
                        Err(e) => {
                            accept_failed("subscription relay", &e).await;
                            continue;
                        }
                    };
                    let Some(a) = acc2.read().unwrap_or_else(|e| e.into_inner()).clone() else {
                        continue;
                    };
                    let Ok(permit) = busy.clone().try_acquire_owned() else {
                        continue;
                    };
                    let app = a2.clone();
                    tokio::spawn(async move {
                        match panel_tls_one(app, tcp, a).await {
                            Err(e) if e != HUNG_UP => eprintln!("subscription relay: {}", e),
                            _ => {}
                        }
                        drop(permit);
                    });
                }
            }));
        }
    }
}

/// `GET /.well-known/acme-challenge/<token>`: the panel's answer to Let's Encrypt for the relay's domain (the Iran
/// server's port 80 forwards only these requests here)
pub(super) async fn acme_challenge(
    axum::extract::Path(token): axum::extract::Path<String>,
) -> Response {
    match crate::certbot::challenge(&format!("/.well-known/acme-challenge/{}", token)) {
        Some(t) => ([(axum::http::header::CONTENT_TYPE, "text/plain")], t).into_response(),
        None => (StatusCode::NOT_FOUND, "").into_response(),
    }
}
