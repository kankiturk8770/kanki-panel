//! SSL with certbot, the simple way: the agent runs certbot on the server the domain points to, with no
//! e-mail. Port 80 is handled by itself, when the certificate is first taken and on every renewal:
//! - nothing on port 80: `certbot --standalone`;
//! - anything else on port 80 (Caddy, nginx, an Xray inbound, a Docker container …): it is stopped for the
//!   few seconds certbot needs and started again right after, even when certbot fails or hangs.
//!
//! certbot renews by itself; the agent also checks every 12 hours and renews a certificate that is close to
//! its end with what holds port 80 at that moment, so a renewal does not fail because the server changed.
//! After a failure it waits before trying again (10 minutes, then longer, up to a day), so a server that
//! Let's Encrypt cannot reach is not disturbed again and again.
use std::path::Path;

mod port80;
mod renew;
mod responder;
mod taken;
#[cfg(test)]
mod tests;
mod units;

use port80::*;
pub use renew::*;
use responder::*;
pub use taken::*;
pub use units::*;

/// Kanki DNS serves `/.well-known/acme-challenge/` on port 80 from here.
pub const WEBROOT: &str = "/var/lib/kanki/acme-webroot";

/// per domain: `<domain>.units` (services using the certificate), `<domain>.fail` (failures in a row + why)
const STATE_DIR: &str = "/var/lib/kanki/certbot";

/// renew when fewer days are left (certbot itself renews at 30)
const RENEW_DAYS: u64 = 25;

/// how long one certbot run may take
const CERTBOT_SECS: u64 = 240;

/// how long a run waits for another one (the panel and the agent share the server) before it gives up
const LOCK_SECS: u64 = 300;

/// in a domain's `.units`: the certificate was taken through the Iran relay (webroot), renewed the same way
const WEBROOT_MARK: &str = "webroot";

/// One certificate job at a time on this server: a mutex for the threads of this process and an flock on the state
/// directory for the other Kanki process (the panel and the agent both run certbot, both edit `.units`)
struct CertLock {
    _inner: std::sync::MutexGuard<'static, ()>,
    file: std::fs::File,
}

fn cert_lock() -> Result<CertLock, String> {
    use std::os::unix::io::AsRawFd;
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let inner = L.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::create_dir_all(STATE_DIR).map_err(|e| format!("SSL: {}: {}", STATE_DIR, e))?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(format!("{}/.lock", STATE_DIR))
        .map_err(|e| format!("SSL: the lock of {}: {}", STATE_DIR, e))?;
    let end = std::time::Instant::now() + std::time::Duration::from_secs(LOCK_SECS);
    loop {
        // SAFETY: the descriptor belongs to `file`, which outlives this call
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(CertLock {
                _inner: inner,
                file,
            });
        }
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::EWOULDBLOCK) {
            return Err(format!("SSL: the lock of {}: {}", STATE_DIR, e));
        }
        if std::time::Instant::now() >= end {
            return Err(format!(
                "SSL: another certificate job here did not end within {} s",
                LOCK_SECS
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

impl Drop for CertLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        // SAFETY: `file` is still open here
        if unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) } != 0 {
            eprintln!(
                "certbot: the lock could not be released: {}",
                std::io::Error::last_os_error()
            );
        }
    }
}

/// certbot is there, or is installed now (apt, without questions)
fn certbot_installed() -> bool {
    crate::sys::apt_ensure("certbot", "certbot", || crate::sys::have("certbot"))
}

/// `certbot certonly <how> -d domain ...` (no shell; `how` are whole arguments)
fn certbot_certonly(domain: &str, how: &[String]) -> (bool, String) {
    let mut args: Vec<&str> = vec!["certonly"];
    args.extend(how.iter().map(|s| s.as_str()));
    args.extend([
        "-d",
        domain,
        "--cert-name",
        domain,
        "--keep-until-expiring",
        "--non-interactive",
        "--agree-tos",
        "--register-unsafely-without-email",
        "--key-type",
        "ecdsa",
    ]);
    crate::sys::run("certbot", &args, CERTBOT_SECS)
}

/// The failures in a row of `domain` and the wait they ask for: Err(why) while still waiting
fn backoff(fail_file: &str) -> Result<(), String> {
    let Ok(t) = std::fs::read_to_string(fail_file) else {
        return Ok(());
    };
    let n: u32 = t
        .lines()
        .next()
        .and_then(|l| l.trim().parse().ok())
        .unwrap_or(1);
    let wait = (600u64 << (n.saturating_sub(1)).min(8)).min(86400);
    let age = std::fs::metadata(fail_file)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.elapsed().ok())
        .map(|e| e.as_secs())
        .unwrap_or(u64::MAX);
    if age < wait {
        return Err(t.lines().skip(1).collect::<Vec<_>>().join(" "));
    }
    Ok(())
}

/// One more failure of `domain`, with why
fn note_fail(fail_file: &str, why: &str) {
    let n: u32 = std::fs::read_to_string(fail_file)
        .ok()
        .and_then(|t| t.lines().next().and_then(|l| l.trim().parse().ok()))
        .unwrap_or(0)
        + 1;
    if let Err(e) = std::fs::write(fail_file, format!("{}\n{}", n, why)) {
        eprintln!("certbot: {}: {}", fail_file, e);
    }
}

/// The certificate is there and good: the failures are forgotten and it is marked as Kanki's own
fn note_ok(domain: &str, fail_file: &str) {
    crate::sys::remove(Path::new(fail_file));
    if let Err(e) = std::fs::write(ours_file(domain), "1") {
        eprintln!("certbot: {}: {}", ours_file(domain), e);
    }
}

/// (certificate chain, private key) files of a domain
pub fn files(domain: &str) -> (String, String) {
    (
        format!("/etc/letsencrypt/live/{}/fullchain.pem", domain),
        format!("/etc/letsencrypt/live/{}/privkey.pem", domain),
    )
}

pub fn have(domain: &str) -> bool {
    Path::new(&files(domain).0).exists() && Path::new(&files(domain).1).exists()
}

pub fn valid_domain(d: &str) -> bool {
    d.parse::<std::net::IpAddr>().is_err()
        && d.contains('.')
        && d.len() <= 253
        // a label never starts or ends with "-" (and so the name can never be read as an option of certbot)
        && d.split('.').all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'))
}

/// A file Kanki DNS may serve for Let's Encrypt: `/.well-known/acme-challenge/<token>`.
pub fn challenge(path: &str) -> Option<String> {
    let token = path.strip_prefix("/.well-known/acme-challenge/")?;
    if token.is_empty()
        || token.len() > 200
        || !token
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return None;
    }
    std::fs::read_to_string(format!("{}/.well-known/acme-challenge/{}", WEBROOT, token)).ok()
}

/// a name that is safe inside the hook commands
fn safe(s: &str) -> bool {
    // never read as an option ("--x.service") by systemctl or docker
    !s.is_empty()
        && !s.starts_with('-')
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"@._-:".contains(&c))
}

/// is the certificate of `domain` close to its end?
fn expiring(domain: &str) -> bool {
    let secs = (RENEW_DAYS * 86400).to_string();
    let (_, out) = crate::sys::run(
        "openssl",
        &[
            "x509",
            "-checkend",
            &secs,
            "-noout",
            "-in",
            &files(domain).0,
        ],
        20,
    );
    out.contains("will expire") && !out.contains("not expire")
}

/// "notAfter=Jan  5 12:00:00 2027 GMT" (openssl) -> unix time
fn parse_end(out: &str) -> Option<i64> {
    let v = out
        .lines()
        .find_map(|l| l.trim().strip_prefix("notAfter="))?;
    let f: Vec<&str> = v.split_whitespace().collect();
    let [mon, day, time, year, "GMT"] = f.as_slice() else {
        return None;
    };
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let m = MONTHS.iter().position(|x| x == mon)? as u32 + 1;
    let t: Vec<u32> = time
        .split(':')
        .map(|x| x.parse().ok())
        .collect::<Option<_>>()?;
    let [h, mi, se] = t.as_slice() else {
        return None;
    };
    crate::util::unix_of(year.parse().ok()?, m, day.parse().ok()?, *h, *mi, *se)
}

/// When the certificate of `domain` ends (unix time), read from the file on disk
pub fn not_after(domain: &str) -> Option<i64> {
    if !valid_domain(domain) || !have(domain) {
        return None;
    }
    parse_end(
        &crate::sys::run(
            "openssl",
            &["x509", "-enddate", "-noout", "-in", &files(domain).0],
            20,
        )
        .1,
    )
}

/// The reason of the last failed certbot run for `domain` (empty when the last one worked)
pub fn last_error(domain: &str) -> String {
    if !valid_domain(domain) {
        return String::new();
    }
    std::fs::read_to_string(format!("{}/{}.fail", STATE_DIR, domain))
        .map(|t| t.lines().skip(1).collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
}

/// The certificate is close to its end: get a new one now (certbot's own renewal may have failed; the
/// waits after a failure still apply). Blocking.
pub fn renew_if_due(domain: &str) {
    if valid_domain(domain) && have(domain) && expiring(domain) {
        if let Err(e) = renew(domain) {
            eprintln!("certbot: renewing {}: {}", domain, e);
        }
    }
}

/// For the panel: when the certificate ends and why it could not be renewed
pub fn health(domain: &str) -> serde_json::Value {
    let end = not_after(domain);
    let now = crate::util::now();
    serde_json::json!({
        "cert_end": end.unwrap_or(0),
        "cert_expired": end.map(|e| e <= now).unwrap_or(false),
        "cert_days": end.map(|e| (e - now).div_euclid(86400)),
        "renew_error": last_error(domain),
    })
}

/// The certificates this machine itself has to keep alive: (domain, server id). The panel's own, and the Iran
/// subscription domain's, which the panel holds since 3.72
pub fn watched(app: &crate::App) -> Vec<(String, String)> {
    let own = app.env.get("DOMAIN").cloned().unwrap_or_default();
    let mut v = vec![(own.trim().to_ascii_lowercase(), "local".to_string())];
    let sub = crate::subiran::settings(app);
    if !sub.server.is_empty() {
        v.push((sub.domain.trim().to_ascii_lowercase(), sub.server));
    }
    v.retain(|(d, _)| valid_domain(d) && have(d));
    v
}

/// The services of Kanki's own that used a certificate and are gone from this server let go of it (`forget`): the
/// panel kept renewing the domain of an Xray it no longer ran, and failed, twice a day. Blocking.
pub fn forget_unused() {
    let Ok(rd) = std::fs::read_dir(STATE_DIR) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(d) = name.strip_suffix(".units").filter(|d| valid_domain(d)) else {
            continue;
        };
        for u in units(d) {
            let ours = u.starts_with("kanki-") && u.ends_with(".service");
            if ours && !Path::new(&format!("/etc/systemd/system/{}", u)).exists() {
                forget(d, &u);
            }
        }
    }
}

/// The certificates `user` took through a relay's port 80 (`ensure_webroot`) for a domain other than `keep` are let go
/// of: the relay is gone or has another domain now. Blocking.
pub fn forget_relayed(user: &str, keep: &str) {
    let marked = std::fs::read_dir(STATE_DIR)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let d = name.strip_suffix(".units")?.to_string();
            let u = units(&d);
            Some((d, u))
        });
    for d in relayed_left(marked, user, keep) {
        forget(&d, user);
    }
}

/// Of the certificates (domain, who uses it), the domains `user` took through a relay that are not `keep`
fn relayed_left(
    all: impl Iterator<Item = (String, Vec<String>)>,
    user: &str,
    keep: &str,
) -> Vec<String> {
    all.filter(|(d, u)| {
        valid_domain(d)
            && !d.eq_ignore_ascii_case(keep.trim())
            && u.iter().any(|x| x == WEBROOT_MARK)
            && u.iter().any(|x| x == user)
    })
    .map(|(d, _)| d)
    .collect()
}

/// What `get_cert` of install.sh has certbot run before a renewal (certbot keeps it in the renewal file)
const INSTALLER_HOOK: &str = "systemctl stop caddy 2>/dev/null || true";

/// Was the certificate with this renewal file taken by Kanki? (the installer and older versions left no mark of their own)
fn taken_by_kanki(renewal: &str) -> bool {
    renewal.contains(WEBROOT) || renewal.contains(INSTALLER_HOOK)
}

/// Get the certificate of `domain` if it is not there yet; `users` = services that use it (told when it is
/// taken or renewed). Blocking.
pub fn ensure(domain: &str, users: &[&str]) -> Result<(), String> {
    if !valid_domain(domain) {
        return Err(format!("SSL: {} is not a domain", domain));
    }
    let lock = cert_lock()?;
    // remember every service that uses the certificate (a domain may serve DNS and Xray together)
    let mut u = units(domain);
    let n = u.len();
    for s in users {
        if safe(s) && !u.iter().any(|x| x == s) {
            u.push(s.to_string());
        }
    }
    if u.len() != n || !Path::new(&units_file(domain)).exists() {
        write_units(domain, &u);
    }
    // 3.85: a certificate at its end is not "there" (an expired one was served until certbot's own timer ran)
    if have(domain) && !expiring(domain) {
        return Ok(());
    }
    obtain(domain, &lock)
}

/// 3.72: a certificate on THIS server for a domain that points to ANOTHER server (the Iran subscription relay, which
/// passes TLS through untouched and forwards only `/.well-known/acme-challenge/` from its port 80 to here). Let's
/// Encrypt is answered from `WEBROOT` (the panel serves it, `subiran::router`); nothing on this server's port 80 is
/// touched. Blocking; the same back-off after a failure as `ensure`.
pub fn ensure_webroot(domain: &str, user: &str) -> Result<(), String> {
    if !valid_domain(domain) {
        return Err(format!("SSL: {} is not a domain", domain));
    }
    let _lock = cert_lock()?;
    // 3.85: marked as taken through the relay (renewed the same way, `renew_due`) and with who uses it (`forget`
    // deletes it when that user goes); without them it was never renewed by Kanki and never deleted
    let mut u = units(domain);
    let n = u.len();
    for s in [WEBROOT_MARK, user] {
        if safe(s) && !u.iter().any(|x| x == s) {
            u.push(s.to_string());
        }
    }
    if u.len() != n {
        write_units(domain, &u);
    }
    webroot_locked(domain)
}

/// `ensure_webroot` with the lock held
fn webroot_locked(domain: &str) -> Result<(), String> {
    if have(domain) && !expiring(domain) {
        return Ok(());
    }
    let fail_file = format!("{}/{}.fail", STATE_DIR, domain);
    backoff(&fail_file)?;
    let fail = |why: String| {
        note_fail(&fail_file, &why);
        Err(why)
    };
    if !certbot_installed() {
        return fail("SSL: certbot could not be installed (apt install certbot)".into());
    }
    write_deploy_hook();
    if let Err(e) = std::fs::create_dir_all(format!("{}/.well-known/acme-challenge", WEBROOT)) {
        return fail(format!("SSL: {}: {}", WEBROOT, e));
    }
    let (ok, out) = certbot_certonly(
        domain,
        &[
            "--webroot".to_string(),
            "-w".to_string(),
            WEBROOT.to_string(),
        ],
    );
    if ok && have(domain) && !expiring(domain) {
        note_ok(domain, &fail_file);
        eprintln!("certbot: {} done (webroot, through the relay)", domain);
        return Ok(());
    }
    let why = out
        .lines()
        .rev()
        .find(|l| l.contains("Detail") || l.contains("Problem") || l.contains("Error"))
        .unwrap_or("certbot failed")
        .trim()
        .to_string();
    fail(format!(
        "SSL for {} on the panel (through the Iran server's port 80) failed: {}",
        domain, why
    ))
}

/// Run certbot for `domain` (a new certificate, or a renewal when it is due), with the certificate lock held.
/// Blocking.
fn obtain(domain: &str, _held: &CertLock) -> Result<(), String> {
    let fail_file = format!("{}/{}.fail", STATE_DIR, domain);
    // after a failure: 10 minutes, then 20, 40 … up to a day
    backoff(&fail_file)?;
    let fail = |why: String| {
        note_fail(&fail_file, &why);
        Err(why)
    };
    if !certbot_installed() {
        return fail("SSL: certbot could not be installed (apt install certbot)".into());
    }
    write_deploy_hook();
    let p = port80();
    if p.me {
        return fail(format!(
            "SSL for {}: port 80 of this server is used by Kanki itself (a tunnel carries port 80, or the panel listens there). Take port 80 out of that tunnel (Tunnels › the tunnel › ports) and press \"Try SSL again\".",
            domain
        ));
    }
    if !p.other.is_empty() {
        return fail(format!(
            "SSL for {}: port 80 is used by {}, which is not a service that can be stopped and started again. Stop it, or run it as a systemd service.",
            domain,
            p.other.join(", ")
        ));
    }
    // Let's Encrypt checks the domain on port 80 (closed again when no certificate is kept here). 3.85: only once it
    // is known that port 80 can be used for it
    crate::fw::sync("acme", vec!["80/tcp".to_string()]);
    let (mut how, give_back) = port80_plan(&p);
    let webroot = how.first().map(|a| a == "--webroot").unwrap_or(false);
    // nothing on port 80: Kanki answers Let's Encrypt itself from the webroot (no second program has to bind the
    // port); when it cannot bind it, certbot --standalone binds it itself and its error names the real reason
    let mut responder = None;
    if give_back.is_empty() && !webroot {
        match Responder::start() {
            Ok(r) => {
                responder = Some(r);
                how = vec![
                    "--webroot".to_string(),
                    "-w".to_string(),
                    WEBROOT.to_string(),
                ];
            }
            Err(e) => eprintln!("certbot: {}; certbot --standalone binds port 80 itself", e),
        }
    }
    if how.first().map(|a| a == "--webroot").unwrap_or(false) {
        if let Err(e) = std::fs::create_dir_all(format!("{}/.well-known/acme-challenge", WEBROOT)) {
            return fail(format!("SSL: {}: {}", WEBROOT, e));
        }
    } else if !give_back.is_empty() {
        let names: Vec<String> = p.units.iter().chain(p.containers.iter()).cloned().collect();
        eprintln!(
            "certbot: port 80 is used by {}: set aside for certbot and given back right after",
            names.join(", ")
        );
    }
    eprintln!("certbot: certificate for {} ...", domain);
    let (ok, out) = certbot_certonly(domain, &how);
    // certbot's post-hook does not run when it hangs and is killed: give port 80 back in any case
    for argv in &give_back {
        if let Some((prog, args)) = argv.split_first() {
            let args: Vec<&str> = args.iter().map(|a| a.as_str()).collect();
            crate::sys::logged("certbot: port 80 back", prog, &args, 90);
        }
    }
    drop(responder);
    if ok && have(domain) && !expiring(domain) {
        note_ok(domain, &fail_file);
        // the services that use it (a name without ".service" marks a user inside the agent itself)
        for u in units(domain)
            .into_iter()
            .filter(|u| u.ends_with(".service") && safe(u) && !READS_AGAIN.contains(&u.as_str()))
        {
            crate::sys::logged("certbot", "systemctl", &["reload-or-restart", &u], 90);
        }
        eprintln!("certbot: {} done", domain);
        return Ok(());
    }
    let why = out
        .lines()
        .rev()
        .find(|l| {
            l.contains("Detail")
                || l.contains("Problem")
                || l.contains("Error")
                || l.contains("Could not")
                || l.contains("Another instance")
        })
        .unwrap_or("certbot failed")
        .trim()
        .to_string();
    fail(explain(domain, &why, &out))
}

/// The reason of a failed certbot run in plain words, with what to do.
fn explain(domain: &str, why: &str, out: &str) -> String {
    let has = |s: &str| out.contains(s);
    let what = if has("Could not bind") || has("Address already in use") {
        let p = port80();
        let v: Vec<String> = p
            .units
            .iter()
            .chain(p.containers.iter())
            .cloned()
            .chain(p.other.iter().cloned())
            .collect();
        format!(
            "port 80 is busy on this server{}",
            if v.is_empty() {
                String::new()
            } else {
                format!(" ({})", v.join(", "))
            }
        )
    } else if has("NXDOMAIN") || has("No valid IP addresses found") || has("DNS problem") {
        format!("{} has no A record yet (or the DNS change has not spread): point it to this server's IP", domain)
    } else if has("Timeout during connect")
        || has("Connection refused")
        || has("Timeout after connect")
        || has("connection reset")
    {
        "Let's Encrypt (outside Iran) could not reach port 80 of this server: the data center or the country's filter blocks port 80 from outside, a firewall of the provider is closed, or the domain points to another IP. Open port 80/TCP in the provider's panel, or switch the domain's record to \"DNS only\" (no CDN) while the certificate is taken".to_string()
    } else if has("too many certificates")
        || has("rateLimited")
        || has("too many failed authorizations")
    {
        "Let's Encrypt's limit for this domain was reached; wait an hour (or a week for the weekly limit) or use another subdomain".to_string()
    } else if has("Invalid response") || has("unauthorized") || has("403") || has("404") {
        format!("Let's Encrypt reached another server for {}: its A record (or a CDN in front) does not lead to this server", domain)
    } else {
        String::new()
    };
    if what.is_empty() {
        format!("SSL for {} failed: {}. {} must point to this server and port 80 must be reachable from outside.", domain, why, domain)
    } else {
        format!("SSL for {} failed: {}. ({})", domain, what, why)
    }
}

const LETSENCRYPT: &str = "/etc/letsencrypt";

/// Deletes the certificate of `domain`, its keys and what renews it (the same files `certbot delete` removes): at once,
/// also when certbot is not there or busy
fn delete_files(root: &Path, domain: &str) -> std::io::Result<()> {
    if !valid_domain(domain) {
        return Err(std::io::Error::other("not a domain"));
    }
    let gone = |r: std::io::Result<()>| match r {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    // the renewal first: a certificate without its files must not be renewed
    gone(std::fs::remove_file(
        root.join("renewal").join(format!("{}.conf", domain)),
    ))?;
    gone(std::fs::remove_dir_all(root.join("live").join(domain)))?;
    gone(std::fs::remove_dir_all(root.join("archive").join(domain)))
}

fn ours_file(domain: &str) -> String {
    format!("{}/{}.ours", STATE_DIR, domain)
}

/// The service `unit` no longer uses the certificate of `domain` (it was removed from this server). When
/// nothing uses it any more, a certificate Kanki got is deleted (no renewals for nothing) and port 80 is
/// closed when no certificate is left. The one this server's own web server shows stays. Blocking.
pub fn forget(domain: &str, unit: &str) {
    if !valid_domain(domain) {
        return;
    }
    let _lock = match cert_lock() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("certbot: {} not forgotten: {}", domain, e);
            return;
        }
    };
    let mut u = units(domain);
    if !u.iter().any(|x| x == unit) && Path::new(&units_file(domain)).exists() && !u.is_empty() {
        return;
    }
    u.retain(|x| x != unit);
    // the webroot mark alone is no user
    if u.iter().any(|x| x != WEBROOT_MARK) {
        write_units(domain, &u);
        return;
    }
    crate::sys::remove(Path::new(&units_file(domain)));
    crate::sys::remove(Path::new(&format!("{}/{}.fail", STATE_DIR, domain)));
    let renewal =
        std::fs::read_to_string(format!("{}/{}.conf", RENEWAL_DIR, domain)).unwrap_or_default();
    let ours = Path::new(&ours_file(domain)).exists() || taken_by_kanki(&renewal);
    let served = match crate::domain::served() {
        Ok(v) => v.iter().any(|d| d.eq_ignore_ascii_case(domain)),
        Err(e) => {
            eprintln!("certbot: {} stays: {}", domain, e);
            true
        }
    };
    if ours && !served {
        match delete_files(Path::new(LETSENCRYPT), domain) {
            Ok(()) => eprintln!(
                "certbot: certificate of {} deleted (nothing uses it any more)",
                domain
            ),
            Err(e) => eprintln!("certbot: the certificate of {} stays: {}", domain, e),
        }
        crate::sys::remove(Path::new(&ours_file(domain)));
    }
    let any_left = std::fs::read_dir(STATE_DIR)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().ends_with(".units"));
    if !any_left {
        crate::fw::close("acme");
    }
}

// ------------------------------------------------------------------ ports other programs hold
