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

/// Kanki DNS serves `/.well-known/acme-challenge/` on port 80 from here.
pub const WEBROOT: &str = "/var/lib/kanki/acme-webroot";
/// per domain: `<domain>.units` (services using the certificate), `<domain>.fail` (failures in a row + why)
const STATE_DIR: &str = "/var/lib/kanki/certbot";
const DEPLOY_HOOK: &str = "/etc/letsencrypt/renewal-hooks/deploy/kanki-restart.sh";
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

fn write_units(domain: &str, u: &[String]) {
    if let Err(e) = std::fs::write(units_file(domain), u.join("\n") + "\n") {
        eprintln!("certbot: {}: {}", units_file(domain), e);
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

/// Who listens on TCP port 80 now.
#[derive(Default, Debug, PartialEq)]
struct Port80 {
    /// systemd services (stopped and started again)
    units: Vec<String>,
    /// Docker containers (stopped and started again)
    containers: Vec<String>,
    /// programs that are not a service: cannot be set aside safely
    other: Vec<String>,
    /// this program itself (a Kanki tunnel that carries port 80): cannot stop itself
    me: bool,
}

/// socket inodes listening on TCP `port` in /proc/net/tcp or tcp6 text
fn listen_inodes(text: &str, port: u16) -> Vec<String> {
    let hex = format!(":{:04X}", port);
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.len() > 9 && f[1].ends_with(&hex) && f[3] == "0A").then(|| f[9].to_string())
        })
        .filter(|i| i != "0")
        .collect()
}

/// (program, pid) of everything listening on TCP port 80 (read from /proc, no tools needed)
fn holders() -> Vec<(String, u32)> {
    let mut inodes = vec![];
    for f in ["/proc/net/tcp", "/proc/net/tcp6"] {
        inodes.extend(
            listen_inodes(&std::fs::read_to_string(f).unwrap_or_default(), 80)
                .into_iter()
                .map(|i| format!("socket:[{}]", i)),
        );
    }
    let mut v = vec![];
    if inodes.is_empty() {
        return v;
    }
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(fds) = std::fs::read_dir(format!("/proc/{}/fd", pid)) else {
            continue;
        };
        if fds.flatten().any(|fd| {
            std::fs::read_link(fd.path())
                .map(|l| inodes.iter().any(|i| Path::new(i) == l))
                .unwrap_or(false)
        }) {
            v.push((
                std::fs::read_to_string(format!("/proc/{}/comm", pid))
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
                pid,
            ));
        }
    }
    v
}

/// the systemd service or scope of a process, from /proc/<pid>/cgroup
fn unit_of(cgroup: &str) -> String {
    cgroup
        .lines()
        .flat_map(|l| l.split('/'))
        .rfind(|s| s.ends_with(".service") || s.ends_with(".scope"))
        .unwrap_or("")
        .to_string()
}

fn port80() -> Port80 {
    let mut p = Port80::default();
    let me = own_unit();
    for (name, pid) in holders() {
        let unit =
            unit_of(&std::fs::read_to_string(format!("/proc/{}/cgroup", pid)).unwrap_or_default());
        if pid == std::process::id() || (!me.is_empty() && unit == me && me.ends_with(".service")) {
            p.me = true;
        } else if let Some(id) = unit
            .strip_prefix("docker-")
            .and_then(|s| s.strip_suffix(".scope"))
        {
            // a container on the host network
            p.containers.push(id.chars().take(12).collect());
        } else if unit == "docker.service" || unit == "containerd.service" {
            // docker-proxy of a published port: that container is stopped below, not Docker
        } else if unit == "kanki-xray.service" {
            // 3.85: an Xray inbound on port 80 is a service like any other: set aside for those seconds and started
            // again (it was refused as "Kanki itself", so no certificate could ever be taken there)
            p.units.push(unit);
        } else if unit.starts_with("kanki") {
            // another Kanki service (a tunnel carrying port 80): never stopped for the certificate,
            // like judge() says; it counts as Kanki itself
            p.me = true;
            p.other.push(unit);
        } else if unit.ends_with(".service") && safe(&unit) {
            p.units.push(unit);
        } else {
            p.other.push(format!(
                "{} (pid {})",
                if name.is_empty() { "?" } else { &name },
                pid
            ));
        }
    }
    // containers publishing port 80 (also without docker-proxy, when Docker forwards the port itself)
    if crate::sys::have("docker") {
        let (ok, ids) = crate::sys::run(
            "docker",
            &["ps", "--filter", "publish=80", "--format", "{{.ID}}"],
            20,
        );
        if ok {
            p.containers.extend(
                ids.lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty()),
            );
        } else {
            eprintln!("certbot: docker ps failed: {}", crate::sys::last_line(&ids));
        }
    }
    p.containers.retain(|c| safe(c));
    for v in [&mut p.units, &mut p.containers, &mut p.other] {
        v.sort();
        v.dedup();
    }
    p
}

/// A program and its arguments
type Argv = Vec<String>;

/// certbot's options for port 80, and the commands (argument lists, run without a shell) that give port 80 back
/// afterwards
fn port80_plan(p: &Port80) -> (Vec<String>, Vec<Argv>) {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    let units: Vec<&str> = p
        .units
        .iter()
        .map(|u| u.as_str())
        .filter(|u| safe(u))
        .collect();
    let containers: Vec<&str> = p
        .containers
        .iter()
        .map(|c| c.as_str())
        .filter(|c| safe(c))
        .collect();
    let mut start: Vec<Argv> = units
        .iter()
        .map(|u| s(&["systemctl", "start", u]))
        .collect();
    start.extend(containers.iter().map(|c| s(&["docker", "start", c])));
    let mut how = s(&["--standalone"]);
    if !start.is_empty() {
        // certbot keeps these for its own renewals and runs them through its own shell: only names `safe` lets
        // through (letters, digits, @ . _ - :, never a leading "-") are in them
        let stop: Vec<String> = units
            .iter()
            .map(|u| format!("systemctl stop {} || true", u))
            .chain(
                containers
                    .iter()
                    .map(|c| format!("docker stop {} || true", c)),
            )
            .collect();
        let back: Vec<String> = units
            .iter()
            .map(|u| format!("systemctl start {} || true", u))
            .chain(
                containers
                    .iter()
                    .map(|c| format!("docker start {} || true", c)),
            )
            .collect();
        how.extend([
            "--pre-hook".to_string(),
            stop.join("; "),
            "--post-hook".to_string(),
            back.join("; "),
        ]);
    }
    (how, start)
}

fn units_file(domain: &str) -> String {
    format!("{}/{}.units", STATE_DIR, domain)
}

fn units(domain: &str) -> Vec<String> {
    std::fs::read_to_string(units_file(domain))
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| safe(l))
        .collect()
}

/// Programs that read a renewed certificate from its files by themselves (Xray within the hour, Hysteria2 with the next
/// connection). 4.3: they were restarted for it, which disconnected everyone on them, for every domain, every two months.
const READS_AGAIN: [&str; 2] = ["kanki-xray.service", "hysteria-server.service"];

/// The hook an older version wrote restarts them: written anew when the program starts
pub fn mend_deploy_hook() {
    if Path::new(DEPLOY_HOOK).exists() {
        write_deploy_hook();
    }
}

/// certbot's own renewals tell what uses the certificate (read from the state dir at that time)
fn write_deploy_hook() {
    let script = format!(
        "#!/bin/sh\n# written by kanki-panel: the services that use a renewed certificate and do not read it again by themselves\nf={}/$(basename \"$RENEWED_LINEAGE\").units\n[ -f \"$f\" ] || exit 0\nwhile read -r u || [ -n \"$u\" ]; do case \"$u\" in {}) ;; *.service) systemctl reload-or-restart \"$u\";; esac; done < \"$f\"\nexit 0\n",
        STATE_DIR,
        READS_AGAIN.join("|")
    );
    if std::fs::read_to_string(DEPLOY_HOOK)
        .map(|t| t != script)
        .unwrap_or(true)
    {
        use std::os::unix::fs::PermissionsExt;
        let res = (|| {
            if let Some(dir) = Path::new(DEPLOY_HOOK).parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(DEPLOY_HOOK, &script)?;
            std::fs::set_permissions(DEPLOY_HOOK, std::fs::Permissions::from_mode(0o755))
        })();
        if let Err(e) = res {
            eprintln!("certbot: {}: {}", DEPLOY_HOOK, e);
        }
    }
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
                mark_ours(d);
                forget(d, &u);
            }
        }
    }
}

/// A certificate certbot renews through Kanki's own webroot was taken by Kanki, by a version that did not mark it yet
fn mark_ours(domain: &str) {
    let conf = std::fs::read_to_string(format!("/etc/letsencrypt/renewal/{}.conf", domain))
        .unwrap_or_default();
    if conf.contains(WEBROOT) && !Path::new(&ours_file(domain)).exists() {
        if let Err(e) = std::fs::write(ours_file(domain), "1") {
            eprintln!("certbot: {}: {}", ours_file(domain), e);
        }
    }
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

/// Answers Let's Encrypt on port 80 from the webroot while certbot runs, when nothing else listens there.
struct Responder {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    th: Option<std::thread::JoinHandle<()>>,
}

/// the requests the responder answers at once
const RESPONDER_MAX: usize = 64;
/// the whole time one request may take, however slowly it trickles in
const RESPONDER_SECS: u64 = 5;

static BUSY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// One request being answered: counted while it lives, also when the answer panics
struct Busy;

impl Busy {
    fn take() -> Option<Busy> {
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
fn bind80(port: u16) -> Result<Vec<std::net::TcpListener>, String> {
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
    fn start() -> Result<Responder, String> {
        let r = Self::on(80)?;
        std::fs::create_dir_all(format!("{}/.well-known/acme-challenge", WEBROOT))
            .map_err(|e| format!("{}: {}", WEBROOT, e))?;
        Ok(r)
    }

    fn on(port: u16) -> Result<Responder, String> {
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
fn answer(mut s: std::net::TcpStream) {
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

fn ours_file(domain: &str) -> String {
    format!("{}/{}.ours", STATE_DIR, domain)
}

/// "Try SSL again" in the panel: forget the waits after earlier failures, so the next round tries at once.
pub fn retry_now() {
    for e in std::fs::read_dir(STATE_DIR).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().ends_with(".fail") {
            crate::sys::remove(&e.path());
        }
    }
}

/// The service `unit` no longer uses the certificate of `domain` (it was removed from this server). When
/// nothing uses it any more, a certificate Kanki got is deleted (no renewals for nothing) and port 80 is
/// closed when no certificate is left. Blocking.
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
    if Path::new(&ours_file(domain)).exists() {
        if crate::sys::have("certbot")
            && crate::sys::logged(
                "certbot",
                "certbot",
                &["delete", "--cert-name", domain, "--non-interactive"],
                60,
            )
        {
            eprintln!(
                "certbot: certificate of {} deleted (nothing uses it any more)",
                domain
            );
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
fn renew(domain: &str) -> Result<(), String> {
    let lock = cert_lock()?;
    if units(domain).iter().any(|u| u == WEBROOT_MARK) {
        webroot_locked(domain)
    } else {
        obtain(domain, &lock)
    }
}

/// Where certbot keeps how each certificate is renewed
const RENEWAL_DIR: &str = "/etc/letsencrypt/renewal";

/// Is a certificate with this renewal file checked over port 80? (one taken through DNS or by hand is not)
fn renews_on_80(conf: &str) -> bool {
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
fn keep_port80() {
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

// ------------------------------------------------------------------ ports other programs hold

/// A program that holds a port a Kanki service of this server needs (Kanki DNS: 53 / 853 / 443 / 80,
/// Xray: its inbound ports), so that service cannot listen there. Shown in the panel (Health).
#[derive(Debug, Clone, PartialEq)]
pub struct Taken {
    pub port: u16,
    pub udp: bool,
    pub prog: String,
    /// its systemd service ("" = not a service)
    pub unit: String,
    /// may be stopped for us: a plain service that listens from outside on nothing but ports we need
    pub free: bool,
    /// why it may not be stopped from the panel
    pub why: String,
    /// the sites it serves (Caddy / nginx), so the admin sees what would go down
    pub serves: Vec<String>,
}

/// services never stopped from the panel, whatever port they hold
const KEEP: &[&str] = &[
    "ssh.service",
    "sshd.service",
    "docker.service",
    "containerd.service",
    "systemd-resolved.service",
];

/// A listening socket: (inode, port, udp, loopback only)
type Sock = (String, u16, bool, bool);

/// The listening sockets of /proc/net/tcp, tcp6, udp or udp6 text.
fn parse_sockets(text: &str, udp: bool) -> Vec<Sock> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() <= 9 || f[3] != if udp { "07" } else { "0A" } || f[9] == "0" {
                return None;
            }
            let (addr, port) = f[1].rsplit_once(':')?;
            let port = u16::from_str_radix(port, 16).ok()?;
            // 127.x.x.x is stored with its first byte last; ::1 and ::ffff:127.x as below
            let lo = match addr.len() {
                8 => addr.ends_with("7F"),
                32 => {
                    addr == "00000000000000000000000001000000"
                        || (addr.starts_with("0000000000000000FFFF0000") && addr.ends_with("7F"))
                }
                _ => false,
            };
            Some((f[9].to_string(), port, udp, lo))
        })
        .collect()
}

fn sockets() -> Vec<Sock> {
    [
        ("/proc/net/tcp", false),
        ("/proc/net/tcp6", false),
        ("/proc/net/udp", true),
        ("/proc/net/udp6", true),
    ]
    .iter()
    .flat_map(|(f, udp)| parse_sockets(&std::fs::read_to_string(f).unwrap_or_default(), *udp))
    .collect()
}

/// pid of each of these socket inodes (read from /proc/<pid>/fd)
fn owners(inodes: &std::collections::HashSet<String>) -> std::collections::HashMap<String, u32> {
    let mut m = std::collections::HashMap::new();
    if inodes.is_empty() {
        return m;
    }
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(fds) = std::fs::read_dir(format!("/proc/{}/fd", pid)) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(l) = std::fs::read_link(fd.path()) else {
                continue;
            };
            let l = l.to_string_lossy();
            if let Some(i) = l.strip_prefix("socket:[").and_then(|x| x.strip_suffix(']')) {
                if inodes.contains(i) {
                    m.insert(i.to_string(), pid);
                }
            }
        }
    }
    m
}

/// Who holds the ports in `need` ((port, udp)), other than the service `own` itself. A listener on
/// 127.0.0.1 only (like systemd-resolved on 53) is left out: it does not stop us from listening.
pub fn taken(need: &[(u16, bool)], own: &str) -> Vec<Taken> {
    let socks: Vec<Sock> = sockets().into_iter().filter(|s| !s.3).collect();
    if !socks.iter().any(|s| need.contains(&(s.1, s.2))) {
        return vec![];
    }
    let inodes = socks.iter().map(|s| s.0.clone()).collect();
    let pid_of = owners(&inodes);
    // (unit, program) of each pid, and every outside port of each unit
    let mut who: std::collections::HashMap<u32, (String, String)> =
        std::collections::HashMap::new();
    let mut unit_ports: std::collections::HashMap<String, Vec<(u16, bool)>> =
        std::collections::HashMap::new();
    for (inode, port, udp, _) in &socks {
        let Some(pid) = pid_of.get(inode) else {
            continue;
        };
        let (unit, _) = who
            .entry(*pid)
            .or_insert_with(|| {
                (
                    unit_of(
                        &std::fs::read_to_string(format!("/proc/{}/cgroup", pid))
                            .unwrap_or_default(),
                    ),
                    std::fs::read_to_string(format!("/proc/{}/comm", pid))
                        .unwrap_or_default()
                        .trim()
                        .to_string(),
                )
            })
            .clone();
        unit_ports.entry(unit).or_default().push((*port, *udp));
    }
    let mut out: Vec<Taken> = vec![];
    for (inode, port, udp, _) in &socks {
        if !need.contains(&(*port, *udp)) {
            continue;
        }
        let Some(pid) = pid_of.get(inode) else {
            continue;
        };
        let (unit, prog) = who.get(pid).cloned().unwrap_or_default();
        if !own.is_empty() && unit == own {
            continue;
        }
        let (free, why) = judge(
            &unit,
            unit_ports.get(&unit).map(|v| v.as_slice()).unwrap_or(&[]),
            need,
        );
        let serves = sites_of(&unit);
        let t = Taken {
            port: *port,
            udp: *udp,
            prog: if prog.is_empty() { "?".into() } else { prog },
            unit,
            free,
            why,
            serves,
        };
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out.sort_by_key(|a| (a.port, a.udp));
    out
}

/// The sites a web server serves, from its config (Caddy: the site addresses of the Caddyfile,
/// nginx: server_name of the enabled sites)
fn sites_of(unit: &str) -> Vec<String> {
    match unit {
        "caddy.service" => {
            caddy_sites(&std::fs::read_to_string("/etc/caddy/Caddyfile").unwrap_or_default())
        }
        "nginx.service" => {
            let mut v: Vec<String> = std::fs::read_dir("/etc/nginx/sites-enabled")
                .into_iter()
                .flatten()
                .flatten()
                .flat_map(|e| nginx_names(&std::fs::read_to_string(e.path()).unwrap_or_default()))
                .collect();
            v.sort();
            v.dedup();
            v
        }
        _ => vec![],
    }
}

/// "dl.example.com {" at the top level of a Caddyfile (not the global options block or a snippet)
fn caddy_sites(text: &str) -> Vec<String> {
    let mut depth = 0i32;
    let mut v = vec![];
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('#') {
            continue;
        }
        if depth == 0 && t.ends_with('{') {
            let head = t.trim_end_matches('{').trim();
            if !head.is_empty() && !head.starts_with('(') {
                v.extend(
                    head.split(|c: char| c == ',' || c.is_whitespace())
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string()),
                );
            }
        }
        depth += t.matches('{').count() as i32 - t.matches('}').count() as i32;
    }
    v
}

fn nginx_names(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("server_name"))
        .flat_map(|r| {
            r.trim_end_matches(';')
                .split_whitespace()
                .map(|s| s.trim_end_matches(';').to_string())
                .collect::<Vec<_>>()
        })
        .filter(|s| !s.is_empty() && s != "_")
        .collect()
}

/// May this service be stopped to free our ports? (no = why not)
fn judge(unit: &str, ports: &[(u16, bool)], need: &[(u16, bool)]) -> (bool, String) {
    if unit.starts_with("kanki") {
        return (false, "another Kanki service".into());
    }
    if unit.starts_with("docker-") || unit == "docker.service" || unit == "containerd.service" {
        return (false, "a Docker container: stop it by hand".into());
    }
    if !unit.ends_with(".service") || !safe(unit) {
        return (false, "not a service: stop it by hand".into());
    }
    if KEEP.contains(&unit) {
        return (false, "a system service".into());
    }
    // UDP on a port we need on TCP is the same site (HTTP/3 on 443), not something else it serves
    let mut other: Vec<String> = ports
        .iter()
        .filter(|p| !need.contains(p) && !(p.1 && need.contains(&(p.0, false))))
        .map(|(p, u)| format!("{}/{}", p, if *u { "udp" } else { "tcp" }))
        .collect();
    other.sort();
    other.dedup();
    if !other.is_empty() {
        return (
            false,
            format!("it also serves {}: change it by hand", other.join(", ")),
        );
    }
    (true, String::new())
}

/// Does a program that is not Kanki listen on this port from outside? (then its firewall rule stays open)
pub fn foreign_listener(port: u16, udp: bool) -> bool {
    let socks: Vec<Sock> = sockets()
        .into_iter()
        .filter(|s| !s.3 && s.1 == port && s.2 == udp)
        .collect();
    if socks.is_empty() {
        return false;
    }
    let inodes = socks.iter().map(|s| s.0.clone()).collect();
    owners(&inodes).values().any(|pid| {
        let unit =
            unit_of(&std::fs::read_to_string(format!("/proc/{}/cgroup", pid)).unwrap_or_default());
        !unit.starts_with("kanki")
    })
}

/// Does anything listen on this port from outside?
pub fn listening(port: u16, udp: bool) -> bool {
    sockets()
        .into_iter()
        .any(|s| !s.3 && s.1 == port && s.2 == udp)
}

/// Every port listened on (also 127.0.0.1 only): (port, udp, program, systemd unit), at most every 20 seconds
/// worked out again (the agent reports it every few seconds).
pub fn listeners() -> Vec<(u16, bool, String, String)> {
    use std::sync::{Mutex, OnceLock};
    type C = Option<(std::time::Instant, Vec<(u16, bool, String, String)>)>;
    static CACHE: OnceLock<Mutex<C>> = OnceLock::new();
    let c = CACHE.get_or_init(|| Mutex::new(None));
    if let Some((at, v)) = c.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if at.elapsed().as_secs() < 20 {
            return v.clone();
        }
    }
    // a listener on 127.0.0.1 only still takes the port (0.0.0.0 cannot be bound next to it)
    let socks: Vec<Sock> = sockets();
    let inodes = socks.iter().map(|s| s.0.clone()).collect();
    let pid_of = owners(&inodes);
    let mut out: Vec<(u16, bool, String, String)> = vec![];
    for (inode, port, udp, _) in &socks {
        let (prog, unit) = match pid_of.get(inode) {
            Some(pid) => (
                std::fs::read_to_string(format!("/proc/{}/comm", pid))
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
                unit_of(
                    &std::fs::read_to_string(format!("/proc/{}/cgroup", pid)).unwrap_or_default(),
                ),
            ),
            // a UDP socket with no process is the kernel's (WireGuard / AmneziaWG)
            None if *udp => ("kernel".to_string(), String::new()),
            None => ("?".to_string(), String::new()),
        };
        let e = (*port, *udp, prog, unit);
        if !out.contains(&e) {
            out.push(e);
        }
    }
    out.sort();
    *c.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), out.clone()));
    out
}

/// Every port listened on from outside (not 127.0.0.1 only): (port, udp, program, systemd unit). Not cached.
pub fn public_listeners() -> Vec<(u16, bool, String, String)> {
    let socks: Vec<Sock> = sockets().into_iter().filter(|s| !s.3).collect();
    let inodes = socks.iter().map(|s| s.0.clone()).collect();
    let pid_of = owners(&inodes);
    let mut out: Vec<(u16, bool, String, String)> = vec![];
    for (inode, port, udp, _) in &socks {
        let (prog, unit) = match pid_of.get(inode) {
            Some(pid) => (
                std::fs::read_to_string(format!("/proc/{}/comm", pid))
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
                unit_of(
                    &std::fs::read_to_string(format!("/proc/{}/cgroup", pid)).unwrap_or_default(),
                ),
            ),
            None if *udp => ("kernel".to_string(), String::new()),
            None => ("?".to_string(), String::new()),
        };
        let e = (*port, *udp, prog, unit);
        if !out.contains(&e) {
            out.push(e);
        }
    }
    out.sort();
    out
}

/// `listeners` as the agent reports it: [[port, udp, program, unit], ...]
pub fn listeners_json() -> serde_json::Value {
    serde_json::Value::Array(
        listeners()
            .into_iter()
            .map(|(p, u, prog, unit)| serde_json::json!([p, u, prog, unit]))
            .collect(),
    )
}

/// The systemd unit this process runs in (kanki-tunnel.service for the agent)
fn own_unit() -> String {
    unit_of(&std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default())
}

/// The panel asked to free our ports from these services: each one that still holds only ports in
/// `need` is stopped and disabled (so it does not take them again after a reboot). Returns the ones
/// stopped. Blocking.
pub fn free_ports(units: &[String], need: &[(u16, bool)]) -> Vec<String> {
    let ok: Vec<String> = taken(need, "")
        .into_iter()
        .filter(|t| t.free && units.contains(&t.unit))
        .map(|t| t.unit)
        .collect();
    let mut done = vec![];
    for u in ok {
        if done.contains(&u) {
            continue;
        }
        if safe(&u) && crate::sys::logged("ports", "systemctl", &["disable", "--now", &u], 90) {
            eprintln!("ports: stopped {} (it held ports Kanki needs here)", u);
            done.push(u);
        }
    }
    done
}

/// `taken`, worked out at most every 30 seconds per service (the agent reports every few seconds).
pub fn taken_cached(need: &[(u16, bool)], own: &str) -> Vec<Taken> {
    use std::sync::{Mutex, OnceLock};
    /// service -> (when, the ports asked, the answer)
    type Cache =
        std::collections::HashMap<String, (std::time::Instant, Vec<(u16, bool)>, Vec<Taken>)>;
    static C: OnceLock<Mutex<Cache>> = OnceLock::new();
    let c = C.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Some((at, n, v)) = c.lock().unwrap_or_else(|e| e.into_inner()).get(own) {
        if at.elapsed().as_secs() < 30 && n.as_slice() == need {
            return v.clone();
        }
    }
    let v = taken(need, own);
    c.lock().unwrap_or_else(|e| e.into_inner()).insert(
        own.to_string(),
        (std::time::Instant::now(), need.to_vec(), v.clone()),
    );
    v
}

/// The JSON the agent reports for a list of taken ports.
pub fn taken_json(v: &[Taken]) -> serde_json::Value {
    serde_json::Value::Array(
        v.iter()
            .map(|t| serde_json::json!({ "port": t.port, "proto": if t.udp { "udp" } else { "tcp" }, "prog": t.prog, "unit": t.unit, "free": t.free, "why": t.why, "serves": t.serves }))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 4.2.1: the certificate the installer took is renewed by certbot itself, over port 80
    #[test]
    fn a_certificate_renewed_over_http_keeps_port_80_open() {
        for (conf, want) in [
            ("version = 2.9.0\n[renewalparams]\nauthenticator = standalone\npre_hook = systemctl stop caddy\n", true),
            ("[renewalparams]\nauthenticator = webroot\n[[webroot_map]]\nx.example.com = /var/www\n", true),
            ("[renewalparams]\nauthenticator=nginx\n", true),
            ("[renewalparams]\nauthenticator = dns-cloudflare\n", false),
            ("[renewalparams]\nauthenticator = manual\npre_hook = echo authenticator standalone\n", false),
            ("", false),
        ] {
            assert_eq!(renews_on_80(conf), want, "{:?}", conf);
        }
    }

    #[test]
    fn openssl_end_dates_are_read_and_junk_is_not() {
        assert_eq!(
            parse_end("notAfter=Jan  5 12:00:00 2027 GMT"),
            Some(1_799_150_400)
        );
        assert_eq!(
            parse_end("subject=x\nnotAfter=Feb 29 00:00:00 2000 GMT\n"),
            Some(951_782_400)
        );
        assert_eq!(parse_end("notAfter=Feb 30 00:00:00 2027 GMT"), None);
        assert_eq!(parse_end("notAfter=Foo 5 12:00:00 2027 GMT"), None);
        assert_eq!(parse_end("notAfter=Jan 5 12:00 2027 GMT"), None);
        assert_eq!(parse_end("notAfter=Jan 5 12:00:00 2027 UTC"), None);
        assert_eq!(parse_end("nothing here"), None);
    }

    #[test]
    fn a_name_is_never_an_option() {
        assert!(valid_domain("a-b.example.com"));
        for d in [
            "-d.example.com",
            "--webroot.example.com",
            "a.-x.com",
            "a-.example.com",
            "example",
            "1.2.3.4",
        ] {
            assert!(!valid_domain(d), "{}", d);
        }
    }

    #[test]
    fn listening_sockets_and_loopback() {
        let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 3500007F:0035 00000000:0000 0A 00000000:00000000 00:00000000 00000000   991        0 111 1\n   1: 00000000:01BB 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 222 1\n   2: 0100A8C0:01BB 0200A8C0:D431 01 00000000:00000000 00:00000000 00000000     0        0 333 1\n";
        assert_eq!(
            parse_sockets(tcp, false),
            vec![
                ("111".to_string(), 53, false, true),
                ("222".to_string(), 443, false, false)
            ]
        );
        let tcp6 = "  sl  local_address remote_address st\n   0: 00000000000000000000000000000000:0050 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000 0 0 444 1\n   1: 00000000000000000000000001000000:07E3 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000 0 0 555 1\n";
        assert_eq!(
            parse_sockets(tcp6, false),
            vec![
                ("444".to_string(), 80, false, false),
                ("555".to_string(), 2019, false, true)
            ]
        );
        let udp = "  sl  local_address rem_address   st\n   0: 00000000:01BB 00000000:0000 07 00000000:00000000 00:00000000 00000000 0 0 666 2\n";
        assert_eq!(
            parse_sockets(udp, true),
            vec![("666".to_string(), 443, true, false)]
        );
    }

    #[test]
    fn finds_who_holds_a_port() {
        // this test process listens on a port: found by /proc with its program name (whether it may be
        // stopped depends on where the tests run: a CI runner is itself a systemd service)
        let l = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let v = taken(&[(port, false)], "");
        assert_eq!(v.len(), 1, "{:?}", v);
        assert_eq!((v[0].port, v[0].udp), (port, false));
        let me = std::fs::read_to_string("/proc/self/comm")
            .unwrap()
            .trim()
            .to_string();
        assert_eq!(v[0].prog, me);
        // nothing on a port that no one holds; 127.0.0.1 only does not count
        let lo = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        assert!(taken(&[(lo.local_addr().unwrap().port(), false)], "").is_empty());
    }

    #[test]
    fn sites_a_web_server_serves() {
        let caddy = "{\n  auto_https off\n}\n(common) {\n  header -Server\n}\n# old\ndl.example.net {\n    root * /var/www/dl\n    file_server\n}\nhttps://a.example.com:2053, b.example.com {\n  handle {\n    respond 404\n  }\n}\n";
        assert_eq!(
            caddy_sites(caddy),
            vec![
                "dl.example.net",
                "https://a.example.com:2053",
                "b.example.com"
            ]
        );
        assert_eq!(nginx_names("server {\n  listen 80;\n  server_name  x.com www.x.com;\n}\nserver { server_name _; }"), vec!["x.com", "www.x.com"]);
    }

    #[test]
    fn what_may_be_stopped_for_our_ports() {
        let need = [
            (53, true),
            (53, false),
            (853, false),
            (443, false),
            (80, false),
        ];
        // Caddy on 80 + 443 (also HTTP/3 on udp 443, its admin on 127.0.0.1 is not counted)
        let caddy = [(80, false), (443, false), (443, true)];
        assert_eq!(judge("caddy.service", &caddy, &need), (true, String::new()));
        // the node API on 2096 behind the same Caddy: not touched
        let (free, why) = judge("caddy.service", &[(443, false), (2096, false)], &need);
        assert!(!free && why.contains("2096/tcp"), "{}", why);
        assert!(!judge("kanki-xray.service", &[(443, false)], &need).0);
        assert!(!judge("sshd.service", &[(443, false)], &need).0);
        assert!(!judge("docker.service", &[(80, false)], &need).0);
        assert!(!judge("session-3.scope", &[(80, false)], &need).0);
        assert!(!judge("", &[(80, false)], &need).0);
    }

    #[test]
    fn reads_the_end_date_openssl_prints() {
        assert_eq!(
            parse_end("notAfter=Jan  5 12:00:00 2027 GMT\n"),
            Some(1799150400)
        );
        assert_eq!(
            parse_end("notAfter=Oct 31 06:37:22 2026 GMT"),
            Some(1793428642)
        );
        assert_eq!(parse_end("Could not open file"), None);
    }

    #[test]
    fn challenge_paths_stay_in_the_webroot() {
        assert!(challenge("/.well-known/acme-challenge/../../etc/passwd").is_none());
        assert!(challenge("/.well-known/acme-challenge/").is_none());
        assert!(challenge("/other").is_none());
        assert!(valid_domain("de.example.com") && !valid_domain("1.2.3.4") && !valid_domain("x"));
    }

    #[test]
    fn port80_holders() {
        let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 31337 1 0000000000000000 100 0 0 10 0
   1: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 4242 1 0000000000000000 100 0 0 10 0
   2: 0A00000F:0050 0A000001:C350 01 00000000:00000000 00:00000000 00000000     0        0 5151 1 0000000000000000 20 4 30 10 -1";
        assert_eq!(listen_inodes(tcp, 80), vec!["31337"]);
        assert_eq!(listen_inodes(tcp, 8080), vec!["4242"]);
        assert_eq!(unit_of("0::/system.slice/caddy.service\n"), "caddy.service");
        assert_eq!(
            unit_of("0::/system.slice/docker-0123456789abcdef.scope\n"),
            "docker-0123456789abcdef.scope"
        );
        assert_eq!(
            unit_of("12:pids:/user.slice/user-0.slice/session-3.scope\n"),
            "session-3.scope"
        );
    }

    #[test]
    fn port80_plans() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        // Caddy and a container: stopped and started again; each hook is one argument, never split by a shell of ours
        let p = Port80 {
            units: vec!["caddy.service".into()],
            containers: vec!["0123456789ab".into()],
            ..Default::default()
        };
        let (how, back) = port80_plan(&p);
        assert_eq!(
            how[2],
            "systemctl stop caddy.service || true; docker stop 0123456789ab || true"
        );
        assert_eq!(
            how[4],
            "systemctl start caddy.service || true; docker start 0123456789ab || true"
        );
        assert_eq!(
            back,
            vec![
                v(&["systemctl", "start", "caddy.service"]),
                v(&["docker", "start", "0123456789ab"])
            ]
        );
        // a name that would be an option or a command is never in a hook
        let p = Port80 {
            units: vec!["--now.service".into(), "a;b.service".into()],
            ..Default::default()
        };
        assert_eq!(port80_plan(&p), (v(&["--standalone"]), vec![]));
        // nothing on port 80
        assert_eq!(
            port80_plan(&Port80::default()),
            (v(&["--standalone"]), vec![])
        );
        assert!(
            !safe("a$(x).service")
                && safe("caddy.service")
                && safe("getty@tty1.service")
                && !safe("-x.service")
                && !safe("")
        );
    }

    #[test]
    fn the_responder_answers_on_both_families_and_drops_slow_clients() {
        use std::io::{Read, Write};
        // a free port on both families
        let port = std::net::TcpListener::bind("[::]:0")
            .or_else(|_| std::net::TcpListener::bind("0.0.0.0:0"))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let r = Responder::on(port).unwrap();
        for a in ["127.0.0.1", "[::1]"] {
            let Ok(mut c) = std::net::TcpStream::connect(format!("{}:{}", a, port)) else {
                continue;
            };
            c.write_all(b"GET /other HTTP/1.1\r\nHost: x\r\n\r\n")
                .unwrap();
            let mut out = String::new();
            c.read_to_string(&mut out).unwrap();
            assert!(out.starts_with("HTTP/1.1 404"), "{}: {}", a, out);
        }
        // a client that sends a byte now and then is cut off at the deadline, not kept for ever
        let mut slow = std::net::TcpStream::connect(format!("127.0.0.1:{}", port)).unwrap();
        let t = std::time::Instant::now();
        let mut buf = [0u8; 64];
        slow.set_read_timeout(Some(std::time::Duration::from_secs(RESPONDER_SECS + 5)))
            .unwrap();
        for _ in 0..(RESPONDER_SECS * 2) {
            if slow.write_all(b"G").is_err() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(700));
            if t.elapsed().as_secs() > RESPONDER_SECS + 1 {
                break;
            }
        }
        let n = slow.read(&mut buf).unwrap_or(0);
        assert_eq!(n, 0, "a half request got an answer");
        assert!(
            t.elapsed().as_secs() <= RESPONDER_SECS + 3,
            "kept {:?}",
            t.elapsed()
        );
        drop(r);
        // every request is counted out again
        let end = std::time::Instant::now() + std::time::Duration::from_secs(RESPONDER_SECS + 2);
        while BUSY.load(std::sync::atomic::Ordering::Acquire) != 0
            && std::time::Instant::now() < end
        {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(BUSY.load(std::sync::atomic::Ordering::Acquire), 0);
        // at most so many at once
        let held: Vec<Busy> = (0..RESPONDER_MAX).map_while(|_| Busy::take()).collect();
        assert_eq!(held.len(), RESPONDER_MAX);
        assert!(Busy::take().is_none());
        drop(held);
        assert!(Busy::take().is_some());
    }
}
