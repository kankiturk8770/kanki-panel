//! The Iran server's side: it takes the subscription's requests and hands them to the panel
use super::*;

/// The HTTPS listener of the agent: started, changed and stopped from the panel's answer.
#[derive(Default)]
pub struct Runner {
    pub(super) cfg: Option<SubCfg>,
    pub(super) task: Option<tokio::task::JoinHandle<()>>,
    pub(super) acme: Option<tokio::task::JoinHandle<()>>,
    pub(super) status: Arc<Mutex<Value>>,
}

impl Runner {
    /// The last config the panel sent (kept on disk, so the link works after a reboot without the panel).
    pub async fn from_disk() -> Runner {
        let mut r = Runner::default();
        match std::fs::read_to_string(CACHE) {
            Ok(t) => match serde_json::from_str::<SubCfg>(&t) {
                Ok(c) => r.apply(Some(c)).await,
                Err(e) => eprintln!("subscription: {} is not readable: {}", CACHE, e),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => eprintln!("subscription: {}: {}", CACHE, e),
        }
        r
    }

    /// Stops a listener task and waits until it is gone (its port is free for the next one)
    pub(super) async fn stop(t: Option<tokio::task::JoinHandle<()>>) {
        if let Some(t) = t {
            t.abort();
            if let Err(e) = t.await {
                if !e.is_cancelled() {
                    eprintln!("subscription: the listener ended with {}", e);
                }
            }
        }
    }

    pub async fn apply(&mut self, want: Option<SubCfg>) {
        if want == self.cfg {
            return;
        }
        Self::stop(self.task.take()).await;
        Self::stop(self.acme.take()).await;
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = Value::Null;
        match &want {
            Some(c) => {
                eprintln!("subscription: https://{}:{}", c.domain, c.port);
                // the relay key is in it: only root reads it
                match serde_json::to_string(c) {
                    Ok(t) => {
                        if let Err(e) = crate::util::write_private(CACHE, &t) {
                            eprintln!("subscription: {} could not be written: {}", CACHE, e);
                        }
                    }
                    Err(e) => eprintln!("subscription: {}", e),
                }
                self.task = Some(if c.passthrough.is_empty() {
                    tokio::spawn(serve(c.clone(), self.status.clone()))
                } else {
                    tokio::spawn(serve_pass(c.clone(), self.status.clone()))
                });
                if c.acme {
                    self.acme = Some(tokio::spawn(acme_serve(
                        c.domain.clone(),
                        c.upstream.clone(),
                        self.status.clone(),
                    )));
                }
            }
            None => crate::sys::remove(std::path::Path::new(CACHE)),
        }
        // the old listener's port is closed and its certificate is no longer renewed here
        if let Some(old) = &self.cfg {
            let same_domain = want
                .as_ref()
                .map(|w| w.domain == old.domain)
                .unwrap_or(false);
            let (d, keep) = (old.domain.clone(), want.as_ref().map(|w| w.port));
            let acme_off = !want.as_ref().map(|w| w.acme).unwrap_or(false);
            let done = tokio::task::spawn_blocking(move || {
                if acme_off {
                    crate::fw::close("subsrv-acme");
                }
                match keep {
                    Some(p) => crate::fw::sync("subsrv", vec![crate::fw::rule(p, false)]),
                    None => crate::fw::close("subsrv"),
                }
                if !same_domain {
                    crate::certbot::forget(&d, SSL_USER);
                }
            })
            .await;
            if let Err(e) = done {
                eprintln!("subscription: closing the old listener: {}", e);
            }
        }
        self.cfg = want;
    }

    /// Null when there is no listener here
    pub fn status(&self) -> Value {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

pub(super) fn acceptor(domain: &str) -> Result<tokio_rustls::TlsAcceptor, String> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let (cf, kf) = crate::certbot::files(domain);
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(&cf)
        .map_err(|e| format!("{}: {:?}", cf, e))?
        .filter_map(|c| c.ok())
        .collect();
    if certs.is_empty() {
        return Err(format!("no certificate in {}", cf));
    }
    let key = PrivateKeyDer::from_pem_file(&kf).map_err(|e| format!("{}: {:?}", kf, e))?;
    let mut c = rustls::ServerConfig::builder_with_provider(crate::util::tls_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| e.to_string())?;
    c.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(tokio_rustls::TlsAcceptor::from(Arc::new(c)))
}

pub(super) fn cert_stamp(domain: &str) -> Option<std::time::SystemTime> {
    std::fs::metadata(crate::certbot::files(domain).0)
        .and_then(|m| m.modified())
        .ok()
}

pub(super) async fn serve(c: SubCfg, status: Arc<Mutex<Value>>) {
    let set = |active: bool, ssl: bool, error: &str| {
        let mut v = json!({ "active": active, "ssl": ssl, "domain": c.domain, "port": c.port, "error": error });
        // when the certificate ends and why it was not renewed: an expired one looked healthy before
        if let (Some(o), Value::Object(h)) = (v.as_object_mut(), crate::certbot::health(&c.domain))
        {
            o.extend(h);
        }
        *status.lock().unwrap_or_else(|e| e.into_inner()) = v;
    };
    loop {
        // SSL first: certbot frees port 80 by itself, and waits after a failure before it tries again
        let d = c.domain.clone();
        let r = tokio::task::spawn_blocking(move || crate::certbot::ensure(&d, &[SSL_USER]))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        let acc = match r.and_then(|_| acceptor(&c.domain)) {
            Ok(a) => a,
            Err(e) => {
                set(false, false, &e);
                tokio::time::sleep(Duration::from_secs(60)).await;
                continue;
            }
        };
        let l = match tokio::net::TcpListener::bind(("0.0.0.0", c.port)).await {
            Ok(l) => l,
            Err(e) => {
                set(false, true, &format!("port {}: {}", c.port, e));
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
        set(true, true, "");
        let mut acc = acc;
        let mut stamp = cert_stamp(&c.domain);
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        let mut ticks: u64 = 0;
        let busy = Arc::new(tokio::sync::Semaphore::new(1024));
        loop {
            tokio::select! {
                a = l.accept() => {
                    let (tcp, peer) = match a {
                        Ok(x) => x,
                        Err(e) => {
                            accept_failed("subscription", &e).await;
                            continue;
                        }
                    };
                    let Ok(permit) = busy.clone().try_acquire_owned() else { continue };
                    let (acc, up, key) = (acc.clone(), c.upstream.clone(), c.relay_key.clone());
                    tokio::spawn(async move {
                        match handle(tcp, peer.ip().to_string(), acc, &up, &key).await {
                            Err(e) if e != HUNG_UP => {
                                eprintln!("subscription: {}: {}", peer.ip(), e)
                            }
                            _ => {}
                        }
                        drop(permit);
                    });
                }
                _ = tick.tick() => {
                    ticks += 1;
                    if ticks.is_multiple_of(30) {
                        // close to its end: renew now (certbot's own timer cannot answer Let's Encrypt
                        // while nothing listens on port 80), then show the new date or the reason
                        let d = c.domain.clone();
                        if let Err(e) = tokio::task::spawn_blocking(move || crate::certbot::renew_if_due(&d)).await {
                            eprintln!("subscription: renewal: {}", e);
                        }
                        let d = c.domain.clone();
                        let h = tokio::task::spawn_blocking(move || crate::certbot::health(&d)).await.unwrap_or(Value::Null);
                        if let (Value::Object(o), Value::Object(h)) = (&mut *status.lock().unwrap_or_else(|e| e.into_inner()), h) {
                            o.extend(h);
                        }
                    }
                    // a renewed certificate: new connections get it
                    let now = cert_stamp(&c.domain);
                    if now != stamp {
                        match acceptor(&c.domain) {
                            Ok(a) => {
                                acc = a;
                                stamp = now;
                                eprintln!("subscription: certificate of {} reloaded", c.domain);
                            }
                            Err(e) => eprintln!("subscription: {}", e),
                        }
                    }
                }
            }
        }
    }
}

/// true for the paths served on the Iran server
pub fn allowed_path(target: &str) -> bool {
    let path = target.split('?').next().unwrap_or("");
    if path.contains("..") || path.contains("//") || path.contains('%') || path.contains('\\') {
        return false;
    }
    if crate::clientdl::is_app(path) {
        return true;
    }
    // the folder itself too (`/assets/panel` without the slash)
    let private = PRIVATE
        .iter()
        .any(|p| path.starts_with(p) || path == p.trim_end_matches('/'));
    !private && PUBLIC.iter().any(|p| path.starts_with(p))
}

/// The request head sent on to the panel and the length of the body that follows it (0 = none), or None when it
/// is not a subscription request. GET / HEAD on every public path; POST only on the
/// mini app's API (`/tg/api/`) with a `Content-Length` of at most `APP_BODY_MAX` (no chunked body). One request per connection: the panel closes it
/// after the answer, so a second request cannot slip through.
pub fn proxy_head(head: &str, client: &str, key: &str) -> Option<(String, usize)> {
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target, ver) = (first.next()?, first.next()?, first.next()?);
    let post = method == "POST" && POST_TO.iter().any(|p| target.starts_with(p));
    if first.next().is_some()
        || !(method == "GET" || method == "HEAD" || post)
        || !ver.starts_with("HTTP/1.")
        || !allowed_path(target)
    {
        return None;
    }
    let (mut body, mut seen_cl) = (0usize, false);
    let mut out = format!("{} {} {}\r\n", method, target, ver);
    for l in lines.filter(|l| !l.is_empty()) {
        // a bare CR or LF inside a line is a line break to the panel's HTTP parser: it would carry a header
        // past the filter below (an X-Forwarded-For of the sender's choosing skips the request limits)
        if l.starts_with(' ') || l.starts_with('\t') || l.contains('\n') || l.contains('\r') {
            return None;
        }
        let name = l
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if post && name == "transfer-encoding" {
            return None;
        }
        if post && name == "content-length" {
            // a second length (even after a first of 0) is a request smuggled behind this one
            if seen_cl {
                return None;
            }
            seen_cl = true;
            let n: usize = l
                .split_once(':')
                .map(|x| x.1.trim())
                .unwrap_or("")
                .parse()
                .ok()?;
            if n > APP_BODY_MAX {
                return None;
            }
            body = n;
            continue;
        }
        if [
            "connection",
            "keep-alive",
            "proxy-connection",
            "upgrade",
            "x-forwarded-for",
            "x-forwarded-proto",
            "x-real-ip",
            "forwarded",
            "te",
            "transfer-encoding",
            "content-length",
            RELAY_HEADER,
        ]
        .contains(&name.as_str())
        {
            continue;
        }
        out.push_str(l);
        out.push_str("\r\n");
    }
    out.push_str(&format!(
        "X-Forwarded-For: {}\r\nX-Forwarded-Proto: https\r\n",
        client
    ));
    // 3.69: the client's address signed for the panel, so its limits count each client, not the relay
    if !key.is_empty() {
        out.push_str(&format!(
            "X-Kanki-Relay: {}\r\n",
            relay_header(key, client, method, target, crate::util::now())
        ));
    }
    if post {
        out.push_str(&format!("Content-Length: {}\r\n", body));
    }
    out.push_str("Connection: close\r\n\r\n");
    Some((out, body))
}

pub(super) async fn handle(
    tcp: tokio::net::TcpStream,
    client: String,
    acc: tokio_rustls::TlsAcceptor,
    upstream: &str,
    key: &str,
) -> Result<(), String> {
    let tls = tokio::time::timeout(Duration::from_secs(10), acc.accept(tcp))
        .await
        .map_err(|_| "tls timeout")?
        .map_err(client_err)?;
    relay(tls, client, upstream, key).await
}

/// Longest a relayed answer may take, and longest it may stay silent (a client that stops reading cannot
/// hold a slot of the relay)
pub(super) const ANSWER_MAX: Duration = Duration::from_secs(600);

pub(super) const IDLE_MAX: Duration = Duration::from_secs(60);

/// Longest one write may wait for the other side to read
pub(super) const WRITE_MAX: Duration = Duration::from_secs(15);

/// An error of `accept()` (out of file handles, a connection reset before it was taken): logged, and the loop
/// waits a moment instead of spinning on it
pub(super) async fn accept_failed(what: &str, e: &std::io::Error) {
    eprintln!("{}: accept: {}", what, e);
    tokio::time::sleep(Duration::from_millis(100)).await;
}

/// `b` written to `w`, which must read it within `WRITE_MAX`
pub(super) async fn write_in_time<W: tokio::io::AsyncWrite + Unpin>(
    w: &mut W,
    b: &[u8],
) -> Result<(), String> {
    match tokio::time::timeout(WRITE_MAX, w.write_all(b)).await {
        Ok(r) => r.map_err(|e| e.to_string()),
        Err(_) => Err("the other side stopped reading".into()),
    }
}

/// The relay's own short answer (`code`), then the end of the connection
pub(super) async fn refuse<S: tokio::io::AsyncWrite + Unpin>(
    c: &mut S,
    code: &str,
) -> Result<(), String> {
    let r = format!("HTTP/1.1 {}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", code, code.len(), code);
    write_in_time(c, r.as_bytes()).await?;
    match tokio::time::timeout(WRITE_MAX, c.shutdown()).await {
        Ok(r) => r.map_err(|e| e.to_string()),
        Err(_) => Err("the client did not take the end".into()),
    }
}

/// A connection that ends before it asked for anything (a scanner, a browser's spare connection), or that the
/// client's side cut (`client_err`): not a fault, never logged
pub(crate) const HUNG_UP: &str = "closed before a request";

/// What went wrong while the client's side was read. Apps and phones that lose their network end a TLS connection
/// without its last word (rustls: «peer closed connection without sending TLS close_notify») or by a reset:
/// ordinary, thousands a day, and nothing the relay did
pub(super) fn client_err(e: std::io::Error) -> String {
    use std::io::ErrorKind::{ConnectionReset, UnexpectedEof};
    match e.kind() {
        UnexpectedEof | ConnectionReset => HUNG_UP.to_string(),
        _ => e.to_string(),
    }
}

/// One request of an app or browser, already past TLS: its head (paths and headers checked by `proxy_head`,
/// every app header kept: X-Kanki-Sub, X-Kanki-Device, X-Kanki-Seal, Authorization) goes to the panel, the
/// answer comes back byte for byte (no redirect, no rewrite)
pub(crate) async fn relay<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    mut tls: S,
    client: String,
    upstream: &str,
    key: &str,
) -> Result<(), String> {
    // the request head
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 4096];
    let end = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                return Ok(i + 4);
            }
            if buf.len() > 16384 {
                return Err("head too big".to_string());
            }
            let n = tls.read(&mut tmp).await.map_err(client_err)?;
            if n == 0 {
                return Err(if buf.is_empty() { HUNG_UP } else { "closed" }.to_string());
            }
            buf.extend_from_slice(&tmp[..n]);
        }
    })
    .await
    .map_err(|_| "read timeout")??;
    let Some((head, body_len)) = std::str::from_utf8(&buf[..end])
        .ok()
        .and_then(|h| proxy_head(h, &client, key))
    else {
        return refuse(&mut tls, "404 Not Found").await;
    };
    // 3.77.1: the app API's small POST body (what came with the head, then the rest, never more than declared)
    let mut body: Vec<u8> = buf[end..].iter().copied().take(body_len).collect();
    if body.len() < body_len {
        let more = tokio::time::timeout(Duration::from_secs(20), async {
            while body.len() < body_len {
                let n = tls.read(&mut tmp).await.map_err(|e| e.to_string())?;
                if n == 0 {
                    return Err("closed".to_string());
                }
                body.extend_from_slice(&tmp[..n.min(body_len - body.len())]);
            }
            Ok(())
        })
        .await;
        if !matches!(more, Ok(Ok(()))) {
            return refuse(&mut tls, "400 Bad Request").await;
        }
    }
    let mut up = match tokio::time::timeout(
        Duration::from_secs(10),
        tokio::net::TcpStream::connect(upstream),
    )
    .await
    {
        Ok(Ok(s)) => s,
        _ => {
            refuse(&mut tls, "502 Bad Gateway").await?;
            return Err("the tunnel to the panel is down".into());
        }
    };
    write_in_time(&mut up, head.as_bytes()).await?;
    if !body.is_empty() {
        write_in_time(&mut up, &body).await?;
    }
    // the answer goes back as it comes; nothing more is sent to the panel
    let (mut ur, _uw) = up.into_split();
    let copied = tokio::time::timeout(ANSWER_MAX, async {
        let mut buf = vec![0u8; 16 << 10];
        loop {
            let n = match tokio::time::timeout(IDLE_MAX, ur.read(&mut buf)).await {
                Ok(Ok(0)) => return Ok(()),
                Ok(Ok(n)) => n,
                Ok(Err(e)) => return Err(e.to_string()),
                Err(_) => return Err("the panel went silent".to_string()),
            };
            write_in_time(&mut tls, &buf[..n]).await?;
        }
    })
    .await
    .map_err(|_| "answer took too long".to_string())
    .and_then(|r| r);
    if let Err(e) = tls.shutdown().await {
        if copied.is_ok() {
            return Err(e.to_string());
        }
    }
    copied
}
