//! The answer to the certificate authority on port 80, when nobody else gives it
use super::*;

/// Answers Let's Encrypt on port 80 from the webroot while certbot runs, when nothing else listens there.
pub(super) struct Responder {
    pub(super) stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) th: Option<std::thread::JoinHandle<()>>,
}

/// the requests the responder answers at once
pub(super) const RESPONDER_MAX: usize = 64;

/// the whole time one request may take, however slowly it trickles in
pub(super) const RESPONDER_SECS: u64 = 5;

pub(super) static BUSY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// One request being answered: counted while it lives, also when the answer panics
pub(super) struct Busy;

impl Busy {
    pub(super) fn take() -> Option<Busy> {
        use std::sync::atomic::Ordering;
        let mut n = BUSY.load(Ordering::Acquire);
        loop {
            if n >= RESPONDER_MAX {
                return None;
            }
            match BUSY.compare_exchange_weak(n, n + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some(Busy),
                Err(now) => n = now,
            }
        }
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// Port 80 on IPv4 and on IPv6 (each on its own socket: a dual-stack `[::]` is not there on every kernel): at
/// least one must bind
pub(super) fn bind80(port: u16) -> Result<Vec<std::net::TcpListener>, String> {
    let mut v = vec![];
    let mut errs = vec![];
    for a in [
        std::net::SocketAddr::from(([0, 0, 0, 0], port)),
        std::net::SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, port)),
    ] {
        let sock = match socket2::Socket::new(
            socket2::Domain::for_address(a),
            socket2::Type::STREAM,
            Some(socket2::Protocol::TCP),
        ) {
            Ok(s) => s,
            Err(e) => {
                errs.push(format!("{}: {}", a, e));
                continue;
            }
        };
        let r = (|| {
            if a.is_ipv6() {
                sock.set_only_v6(true)?;
            }
            sock.set_reuse_address(true)?;
            sock.bind(&a.into())?;
            sock.listen(128)?;
            sock.set_nonblocking(true)
        })();
        match r {
            Ok(()) => v.push(sock.into()),
            Err(e) => errs.push(format!("{}: {}", a, e)),
        }
    }
    if v.is_empty() {
        return Err(format!("port {}: {}", port, errs.join("; ")));
    }
    Ok(v)
}

impl Responder {
    /// port 80, with the webroot certbot writes the challenges into
    pub(super) fn start() -> Result<Responder, String> {
        let r = Self::on(80)?;
        std::fs::create_dir_all(format!("{}/.well-known/acme-challenge", WEBROOT))
            .map_err(|e| format!("{}: {}", WEBROOT, e))?;
        Ok(r)
    }

    pub(super) fn on(port: u16) -> Result<Responder, String> {
        let ls = bind80(port)?;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let st = stop.clone();
        let th = std::thread::spawn(move || {
            while !st.load(std::sync::atomic::Ordering::Relaxed) {
                let mut any = false;
                for l in &ls {
                    let Ok((s, _)) = l.accept() else { continue };
                    any = true;
                    // 3.68: at most RESPONDER_MAX at once, each done within RESPONDER_SECS: slow clients cannot make
                    // threads without end while certbot runs
                    let Some(b) = Busy::take() else { continue };
                    std::thread::spawn(move || {
                        let _busy = b;
                        answer(s);
                    });
                }
                if !any {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        });
        Ok(Responder { stop, th: Some(th) })
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(t) = self.th.take() {
            if t.join().is_err() {
                eprintln!("certbot: the port 80 responder ended with a panic");
            }
        }
    }
}

/// one HTTP request: the challenge file, or 404
pub(super) fn answer(mut s: std::net::TcpStream) {
    use std::io::{Read, Write};
    // one deadline for the whole request (a read timeout alone restarts with every byte that trickles in)
    let end = std::time::Instant::now() + std::time::Duration::from_secs(RESPONDER_SECS);
    let set = s
        .set_nonblocking(false)
        .and_then(|_| s.set_write_timeout(Some(std::time::Duration::from_secs(RESPONDER_SECS))));
    if set.is_err() {
        return;
    }
    let mut buf = Vec::new();
    let mut tmp = [0u8; 2048];
    while buf.len() < 8192 && !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let left = end.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() || s.set_read_timeout(Some(left)).is_err() {
            return;
        }
        match s.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            // the deadline passed with half a request: no answer
            Err(_) => return,
        }
    }
    let head = String::from_utf8_lossy(&buf);
    let path = head
        .lines()
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .unwrap_or("");
    let reply = match challenge(path) {
        Some(body) => format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body),
        None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
    };
    // a client gone before the answer: nothing to do about it
    if s.write_all(reply.as_bytes()).is_err() {
        return;
    }
    if let Err(e) = s.flush() {
        eprintln!("certbot: port 80 answer: {}", e);
    }
}
