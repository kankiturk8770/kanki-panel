//! Renewals before the end
use super::*;

/// "Try SSL again" in the panel: forget the waits after earlier failures, so the next round tries at once.
pub fn retry_now() {
    for e in std::fs::read_dir(STATE_DIR).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().ends_with(".fail") {
            crate::sys::remove(&e.path());
        }
    }
}

/// Renew the certificates that are close to their end with what holds port 80 now (in case certbot's own
/// renewal failed because the server changed since). Blocking.
pub fn renew_due() {
    // a panel being moved keeps its hands off (the new server takes the certificates)
    if crate::migrate::frozen() {
        return;
    }
    let Ok(rd) = std::fs::read_dir(STATE_DIR) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(d) = name.strip_suffix(".units") else {
            continue;
        };
        if valid_domain(d) && have(d) && expiring(d) {
            if let Err(e) = renew(d) {
                eprintln!("certbot: renewing {}: {}", d, e);
            }
        }
    }
}

/// A new certificate for `domain` the way it was taken (through the relay, or on this server's port 80)
pub(super) fn renew(domain: &str) -> Result<(), String> {
    let lock = cert_lock()?;
    if units(domain).iter().any(|u| u == WEBROOT_MARK) {
        webroot_locked(domain)
    } else {
        obtain(domain, &lock)
    }
}

/// Where certbot keeps how each certificate is renewed
pub(super) const RENEWAL_DIR: &str = "/etc/letsencrypt/renewal";

/// Is a certificate with this renewal file checked over port 80? (one taken through DNS or by hand is not)
pub(super) fn renews_on_80(conf: &str) -> bool {
    conf.lines()
        .filter_map(|l| l.split_once('='))
        .any(|(k, v)| {
            k.trim() == "authenticator"
                && matches!(v.trim(), "standalone" | "webroot" | "nginx" | "apache")
        })
}

/// 4.2.1: port 80 stays open in the firewall while a certificate here renews over it. Nothing listens there between
/// renewals, so it counted as unused and was closed: the certificate the installer took (certbot's own timer renews it)
/// could not be renewed behind a firewall, and the server went off the panel when it ended. Blocking.
pub(super) fn keep_port80() {
    let files = match std::fs::read_dir(RENEWAL_DIR) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            crate::fw::close("cert");
            return;
        }
        // not known: whatever is open stays open
        Err(e) => {
            eprintln!("certbot: {}: {}", RENEWAL_DIR, e);
            return;
        }
    };
    let needs = files
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|x| x == "conf"))
        .any(|f| match std::fs::read_to_string(f.path()) {
            Ok(t) => renews_on_80(&t),
            Err(e) => {
                eprintln!("certbot: {}: {}", f.path().display(), e);
                true
            }
        });
    if needs {
        crate::fw::sync("cert", ["80/tcp".to_string()]);
    } else {
        crate::fw::close("cert");
    }
}

/// every 12 hours (a thread: certbot blocks)
pub fn renew_loop() {
    std::thread::spawn(|| loop {
        keep_port80();
        std::thread::sleep(std::time::Duration::from_secs(1800));
        forget_unused();
        renew_due();
        std::thread::sleep(std::time::Duration::from_secs(12 * 3600 - 1800));
    });
}
