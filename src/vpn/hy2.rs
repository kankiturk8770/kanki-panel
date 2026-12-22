//! Hysteria2 on a server: its own API (counters, open connections), its config (the ACL, the key of the login check, the
//! panel's settings) and the passwords. Who is logged in and who may is in `hy2meter`.
use crate::hy2meter::SERVICE;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// The local Hysteria2 stats API: one shared client with a short timeout, so a Hysteria that hangs
/// cannot hold the sync round (traffic, limits and the online list of every server)
fn client() -> &'static reqwest::Client {
    static C: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .no_proxy()
            .build()
            .unwrap_or_default()
    })
}

/// 3.85: the longest answer of Hysteria's API that is read (a broken one never fills the agent's memory)
const MAX_ANSWER: usize = 16 << 20;

async fn ask(port: &str, secret: &str, path: &str) -> Result<serde_json::Value, String> {
    let e = |e: reqwest::Error| format!("its API ({}): {}", path, crate::pin::error_text(&e));
    let r = client()
        .get(format!("http://127.0.0.1:{}{}", port, path))
        .header("Authorization", secret)
        .send()
        .await
        .map_err(e)?;
    if !r.status().is_success() {
        return Err(format!("its API ({}) answered {}", path, r.status()));
    }
    let body = crate::util::body_capped(r, MAX_ANSWER)
        .await
        .map_err(|e| format!("its API ({}): {}", path, e))?;
    serde_json::from_slice(&body).map_err(|e| format!("its API ({}): {}", path, e))
}

/// Bytes since Hysteria started, by login id: (received, sent). They are read, never cleared (`hy2meter`)
pub async fn traffic(port: &str, secret: &str) -> Result<crate::hy2meter::Traffic, String> {
    let v = ask(port, secret, "/traffic").await?;
    let n = |x: &serde_json::Value| x.as_i64().unwrap_or(0).max(0);
    Ok(v.as_object()
        .into_iter()
        .flatten()
        .map(|(id, x)| (id.clone(), (n(&x["rx"]), n(&x["tx"]))))
        .collect())
}

/// Open connections by login id
pub async fn online(port: &str, secret: &str) -> Result<crate::hy2meter::Open, String> {
    let v = ask(port, secret, "/online").await?;
    Ok(v.as_object()
        .into_iter()
        .flatten()
        .map(|(id, x)| (id.clone(), x.as_i64().unwrap_or(0)))
        .collect())
}

/// Ends the connections of these login ids at once (Hysteria's `POST /kick`, 3.68): a user who was deleted, disabled,
/// frozen, expired or ran out of data is cut off now. Only ids that are open: Hysteria keeps the order for one that is not
/// and cuts its next connection.
pub async fn end(port: &str, secret: &str, ids: &[String]) {
    if port.is_empty() || ids.is_empty() {
        return;
    }
    let r = client()
        .post(format!("http://127.0.0.1:{}/kick", port))
        .header("Authorization", secret)
        .json(&ids)
        .send()
        .await;
    match r {
        Ok(r) if r.status().is_success() => {}
        Ok(r) => eprintln!(
            "hysteria2: ending {} connections answered {}",
            ids.len(),
            r.status()
        ),
        Err(e) => eprintln!(
            "hysteria2: ending {} connections failed: {}",
            ids.len(),
            e.without_url()
        ),
    }
}

/// What Hysteria2's users may not reach (3.68): this server's loopback (the panel, the stats API, `/hy2/auth`
/// and the other local services), private and link-local networks (the provider's other machines, cloud
/// metadata at 169.254.169.254).
/// 3.85: also the unspecified IPv6 address and multicast.
/// 3.85.1: never `::ffff:0:0/96`: Go (Hysteria) reads that network as 0.0.0.0/0, so it refused every IPv4
/// address and no client could connect. A mapped address is checked as the IPv4 address it is, so the IPv4 rules
/// already cover it.
pub const ACL: &str = "acl:\n  inline:\n    - reject(127.0.0.0/8)\n    - reject(::1)\n    - reject(::/128)\n    - reject(localhost)\n    - reject(0.0.0.0/8)\n    - reject(10.0.0.0/8)\n    - reject(100.64.0.0/10)\n    - reject(169.254.0.0/16)\n    - reject(172.16.0.0/12)\n    - reject(192.168.0.0/16)\n    - reject(fc00::/7)\n    - reject(fe80::/10)\n    - reject(ff00::/8)\n";

/// The ACLs Kanki wrote before, oldest first (3.22.2 to 3.67: loopback only; 3.68 to 3.84; 3.85.0, which refused
/// every IPv4 address): replaced by `ACL`
const OLD_ACLS: [&str; 3] = [
    "acl:\n  inline:\n    - reject(127.0.0.0/8)\n    - reject(::1)\n    - reject(localhost)\n",
    "acl:\n  inline:\n    - reject(127.0.0.0/8)\n    - reject(::1)\n    - reject(localhost)\n    - reject(0.0.0.0/8)\n    - reject(10.0.0.0/8)\n    - reject(100.64.0.0/10)\n    - reject(169.254.0.0/16)\n    - reject(172.16.0.0/12)\n    - reject(192.168.0.0/16)\n    - reject(fc00::/7)\n    - reject(fe80::/10)\n",
    "acl:\n  inline:\n    - reject(127.0.0.0/8)\n    - reject(::1)\n    - reject(::/128)\n    - reject(localhost)\n    - reject(0.0.0.0/8)\n    - reject(10.0.0.0/8)\n    - reject(100.64.0.0/10)\n    - reject(169.254.0.0/16)\n    - reject(172.16.0.0/12)\n    - reject(192.168.0.0/16)\n    - reject(::ffff:0:0/96)\n    - reject(fc00::/7)\n    - reject(fe80::/10)\n    - reject(ff00::/8)\n",
];

/// The config with Kanki's ACL: added when there is none, the old loopback-only one is widened; an ACL the
/// admin wrote by hand is left alone (None = nothing to change)
pub fn with_acl(t: &str) -> Option<String> {
    if t.contains(ACL) {
        return None;
    }
    // the newest old one first: the 3.68 ACL starts with the loopback-only one
    for old in OLD_ACLS.iter().rev() {
        if t.contains(old) {
            return Some(t.replacen(old, ACL, 1));
        }
    }
    if t.lines().any(|l| l.trim_start().starts_with("acl:")) {
        return None;
    }
    Some(if t.ends_with('\n') {
        format!("{}{}", t, ACL)
    } else {
        format!("{}\n{}", t, ACL)
    })
}

/// Hysteria2 must not let its users reach this server's own loopback or private networks. Configs written
/// before have no ACL or the loopback-only one: Kanki's is put in once and Hysteria restarted (back to the
/// old config if it does not start with it). Blocking; an error is returned so the caller tries again later.
pub fn ensure_acl() -> Result<(), String> {
    let Some(t) = conf()? else {
        ACL_OFF.store(false, Ordering::Relaxed);
        return Ok(());
    };
    let Some(new) = with_acl(&t) else {
        ACL_OFF.store(false, Ordering::Relaxed);
        return Ok(());
    };
    // 3.85.2: after a refused ACL the next try waits (each try restarts Hysteria twice)
    let since = crate::util::now() - ACL_REFUSED_AT.load(Ordering::Relaxed);
    if since < ACL_RETRY_AFTER {
        return Err(String::new());
    }
    if !starts_with(HY2_CONF, &t, &new, &running, &restart)? {
        // Hysteria does not start with this ACL: the users come first, the old config is back. 3.85.2: this is
        // not taken as done: the panel shows the server as unsafe (`acl_off`) and the ACL is tried again later
        ACL_OFF.store(true, Ordering::Relaxed);
        ACL_REFUSED_AT.store(crate::util::now(), Ordering::Relaxed);
        return Err(format!("it did not start with the ACL, the previous config is back: its users can reach this server's loopback and private networks until it does (tried again in {} minutes)", ACL_RETRY_AFTER / 60));
    }
    ACL_OFF.store(false, Ordering::Relaxed);
    eprintln!(
        "hysteria2: its users can no longer reach this server's loopback or private networks (acl)"
    );
    Ok(())
}

/// Hysteria's config (None = there is no Hysteria on this server)
fn conf() -> Result<Option<String>, String> {
    match std::fs::read_to_string(HY2_CONF) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {}", HY2_CONF, e)),
    }
}

/// Puts `new` in place of the config `old` and restarts Hysteria when it runs. False: it did not start with it, `old` is
/// back and it runs with that again.
fn starts_with(
    path: &str,
    old: &str,
    new: &str,
    running: &dyn Fn() -> bool,
    restart: &dyn Fn() -> Result<bool, String>,
) -> Result<bool, String> {
    let was = running();
    write_conf(path, new).map_err(|e| format!("{}: {}", path, e))?;
    if !was {
        return Ok(true);
    }
    let up = restart();
    if up == Ok(true) {
        return Ok(true);
    }
    write_conf(path, old)
        .map_err(|e| format!("its previous config could not be put back: {}", e))?;
    if !restart()? {
        return Err("it does not start with its previous config either".into());
    }
    up
}

/// The settings this Hysteria did not start with (its config went back): not tried again until they are changed
fn refused() -> &'static std::sync::Mutex<Option<crate::hy2conf::Hy2>> {
    static R: std::sync::Mutex<Option<crate::hy2conf::Hy2>> = std::sync::Mutex::new(None);
    &R
}

/// Hysteria runs without the panel's settings because it did not start with them (shown in the panel)
pub fn settings_refused() -> bool {
    refused()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some()
}

/// Puts the panel's settings of Hysteria2 (its page › Settings) into this server's config. Hysteria is restarted only
/// when they changed, and gets its previous config back when it does not start with them. `pass` = the password of its
/// disguise. The ports its users may hop over are the firewall's: they follow without a restart. Blocking.
pub fn settle(c: &crate::hy2conf::Hy2, pass: &str) -> Result<(), String> {
    // one at a time: the panel's own round and a request of the panel may meet
    let mut no = refused().lock().unwrap_or_else(|e| e.into_inner());
    if no.as_ref() == Some(c) {
        return Ok(());
    }
    let Some(old) = conf()? else {
        return Ok(());
    };
    // (a firewall that refuses them keeps nothing else back)
    let hop = match crate::hy2conf::hop(crate::hy2conf::hop_range(c), &old) {
        Ok(()) => {
            *hop_now().lock().unwrap_or_else(|e| e.into_inner()) = c.hop.clone();
            Ok(())
        }
        e => e,
    };
    let Some(new) = c.put_in(&old, pass) else {
        *no = None;
        return hop;
    };
    if !starts_with(HY2_CONF, &old, &new, &running, &restart)? {
        *no = Some(c.clone());
        return Err("it did not start with its new settings; the previous config is back".into());
    }
    *no = None;
    eprintln!("hysteria2: settings changed");
    hop
}

/// The ports that lead to Hysteria now, as the firewall took them
fn hop_now() -> &'static std::sync::Mutex<String> {
    static H: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    &H
}

/// What this server's Hysteria really has (the links are made from it, not from what the panel wishes)
#[derive(Default)]
pub struct Running {
    /// "salamander", "gecko" or "none" ("" = no Hysteria here)
    pub obfs: String,
    pub hop: String,
    /// SHA-256 of its certificate
    pub pin: String,
}

pub fn running_with() -> Running {
    let t = match conf() {
        Ok(Some(t)) => t,
        Ok(None) => return Running::default(),
        Err(e) => {
            eprintln!("hysteria2: {}", e);
            return Running::default();
        }
    };
    let obfs = match crate::hy2conf::obfs_of(&t).0 {
        k if k.is_empty() => "none".to_string(),
        k => k,
    };
    let cert = t
        .lines()
        .find_map(|l| l.trim().strip_prefix("cert:"))
        .and_then(|p| std::fs::read_to_string(p.trim()).ok());
    Running {
        obfs,
        hop: hop_now().lock().unwrap_or_else(|e| e.into_inner()).clone(),
        pin: cert.as_deref().and_then(cert_pin).unwrap_or_default(),
    }
}

/// SHA-256 of the first certificate in a PEM file, as `pinSHA256` in a link wants it
fn cert_pin(pem: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    let body = pem.split_once("-----BEGIN CERTIFICATE-----")?.1;
    let b64: String = body
        .split_once("-----END CERTIFICATE-----")?
        .0
        .split_whitespace()
        .collect();
    let der = crate::util::b64decode(&b64).filter(|d| !d.is_empty())?;
    Some(hex::encode(Sha256::digest(der)))
}

/// Hysteria's config file
const HY2_CONF: &str = "/etc/hysteria/config.yaml";

/// 3.85.2: Hysteria runs without Kanki's ACL because it did not start with it (shown in the panel)
static ACL_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// When it last refused the ACL (unix seconds), and how long the next try waits
static ACL_REFUSED_AT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
const ACL_RETRY_AFTER: i64 = 6 * 3600;

/// Whether Hysteria runs without Kanki's ACL on this server
pub fn acl_off() -> bool {
    ACL_OFF.load(Ordering::Relaxed)
}

/// Hysteria's config: written atomically 0600, then root:hysteria 0640 so the service can read it
fn write_conf(path: &str, text: &str) -> std::io::Result<()> {
    crate::util::write_private(path, text)?;
    crate::util::service_readable(path, "hysteria")
}

/// What Kanki adds to the service the official installer makes, in a file of its own
const DROP_IN: &str = "/etc/systemd/system/hysteria-server.service.d/kanki.conf";
/// 4.3: the official service is not started again after a crash, and its program may read and write whatever its user
/// may. Its log names the sites its users failed to reach: errors only.
const UNIT_MORE: &str = "# written by Kanki
[Unit]
StartLimitIntervalSec=0

[Service]
Restart=on-failure
RestartSec=2
RestartSteps=6
RestartMaxDelaySec=60
LimitNOFILE=1048576
Environment=HYSTERIA_LOG_LEVEL=error
WorkingDirectory=/
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
PrivateDevices=true
ProtectKernelTunables=true
ProtectKernelModules=true
ProtectKernelLogs=true
ProtectControlGroups=true
ProtectClock=true
ProtectHostname=true
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX AF_NETLINK
RestrictNamespaces=true
RestrictRealtime=true
RestrictSUIDSGID=true
LockPersonality=true
MemoryDenyWriteExecute=true
SystemCallArchitectures=native
SystemCallFilter=@system-service
SystemCallErrorNumber=EPERM
";

/// The addition is in place. Hysteria is not restarted for it: starting it again after a crash works at once, the rest
/// from its next start on. Blocking.
pub fn ensure_unit() -> Result<(), String> {
    if conf()?.is_none() || std::fs::read_to_string(DROP_IN).is_ok_and(|t| t == UNIT_MORE) {
        return Ok(());
    }
    let e = |e: std::io::Error| format!("{}: {}", DROP_IN, e);
    if let Some(d) = std::path::Path::new(DROP_IN).parent() {
        std::fs::create_dir_all(d).map_err(e)?;
    }
    crate::util::write_private(DROP_IN, UNIT_MORE)
        .and_then(|_| crate::util::chmod_if_present(DROP_IN, 0o644))
        .map_err(e)?;
    let (ok, out) = crate::sys::run("systemctl", &["daemon-reload"], 60);
    if ok {
        Ok(())
    } else {
        Err(format!(
            "systemctl daemon-reload: {}",
            crate::sys::last_line(&out)
        ))
    }
}

fn running() -> bool {
    crate::sys::service_pid(SERVICE).is_some()
}

/// How long a Hysteria that was just started may take until it answers
const START: Duration = Duration::from_secs(15);

/// Restarts Hysteria: does it run with the config it finds? It answers on its own API once it took the config; one it
/// does not take ends it within a moment.
fn restart() -> Result<bool, String> {
    let (ok, out) = crate::sys::run("systemctl", &["restart", SERVICE], 30);
    if !ok {
        return Err(format!(
            "systemctl restart {}: {}",
            SERVICE,
            crate::sys::last_line(&out)
        ));
    }
    let api = conf()?.as_deref().and_then(api_addr);
    let started = std::time::Instant::now();
    while started.elapsed() < START {
        if !running() {
            return Ok(false);
        }
        match api {
            Some(a) if std::net::TcpStream::connect_timeout(&a, Duration::from_secs(1)).is_ok() => {
                return Ok(true)
            }
            // (without its API there is only the process to look at)
            None if started.elapsed() > Duration::from_secs(3) => return Ok(true),
            _ => std::thread::sleep(Duration::from_millis(200)),
        }
    }
    Ok(false)
}

/// Where the config makes Hysteria answer about its users («trafficStats: listen:»)
fn api_addr(conf: &str) -> Option<std::net::SocketAddr> {
    let mut l = conf
        .lines()
        .skip_while(|l| !l.starts_with("trafficStats:"))
        .skip(1)
        .take_while(|l| l.starts_with([' ', '\t']));
    l.find_map(|l| l.trim().strip_prefix("listen:"))?
        .trim()
        .trim_matches(['"', '\''])
        .parse()
        .ok()
}

/// The key Hysteria's login check sends to `/hy2/auth` (3.65). Hysteria cannot sign a request, so its
/// auth URL carries a key only this machine knows (`?k=`, file mode 0600); with the key in place a call
/// without it, or with another, is refused even from the loopback.
pub const AUTH_KEY_FILE: &str = "/etc/kanki/hy2-auth.key";

/// Kanki had to keep Hysteria without the key (an older Hysteria did not start with it): only then does
/// `/hy2/auth` answer without a key (3.68: otherwise a missing key file means no login at all)
pub const KEYLESS_MARK: &str = "/etc/kanki/hy2-auth.keyless";

pub fn keyless_allowed() -> bool {
    std::path::Path::new(KEYLESS_MARK).exists()
}

fn set_keyless(mark: &str, on: bool) -> std::io::Result<()> {
    if on {
        crate::util::write_private(
            mark,
            "the Hysteria of this server runs without the /hy2/auth key\n",
        )
    } else {
        remove_if_present(mark)
    }
}

pub fn remove_if_present(path: &str) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        x => x,
    }
}

/// The key `/hy2/auth` asks for (None = no key file)
pub fn auth_key() -> Option<String> {
    key_in(AUTH_KEY_FILE)
}

fn key_in(path: &str) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|k| k.trim().to_string())
        .filter(|k| k.len() >= 32)
}

/// `conf` with the key on its `/hy2/auth` URL: (new config, key in it). A URL that already has a key keeps
/// it; None when the config has no such URL (no Hysteria here, or an auth this panel did not write). The URL
/// may be quoted, carry a comment after it or a query of its own (then the key goes in as `&k=`).
pub fn with_auth_key(conf: &str, key: &str) -> Option<(String, String)> {
    let mut out = String::with_capacity(conf.len() + 80);
    let mut used: Option<String> = None;
    for line in conf.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        if used.is_none() {
            if let Some((head, url, quote, tail)) = auth_url(body) {
                if let Some(k) = url_key(url) {
                    used = Some(k.to_string());
                    out.push_str(line);
                    continue;
                }
                let sep = if url.contains('?') { '&' } else { '?' };
                out.push_str(&format!(
                    "{}{}{}{}k={}{}{}{}",
                    head,
                    quote,
                    url,
                    sep,
                    key,
                    quote,
                    tail,
                    &line[body.len()..]
                ));
                used = Some(key.to_string());
                continue;
            }
        }
        out.push_str(line);
    }
    used.filter(|k| k.len() >= 32 && k.bytes().all(|c| c.is_ascii_alphanumeric()))
        .map(|k| (out, k))
}

/// A `url:` line that points at this machine's `/hy2/auth`: (everything up to the value, the URL, its quote
/// ("" when bare), what follows the value: a comment or spaces)
fn auth_url(body: &str) -> Option<(&str, &str, &str, &str)> {
    let t = body.trim_start();
    let rest = t.strip_prefix("url:")?;
    let v = rest.trim_start();
    let head = &body[..body.len() - v.len()];
    let (url, quote, tail) = match v.chars().next() {
        Some(q @ ('"' | '\'')) => {
            let end = v[1..].find(q)? + 1;
            (&v[1..end], &v[..1], &v[end + 1..])
        }
        _ => {
            let end = v.find(" #").or_else(|| v.find("\t#")).unwrap_or(v.len());
            let url = v[..end].trim_end();
            (url, "", &v[url.len()..])
        }
    };
    let path = url.strip_prefix("http://127.0.0.1:")?;
    let path = path.split(['?', '#']).next().unwrap_or("");
    path.contains("/hy2/auth")
        .then_some((head, url, quote, tail))
}

/// The `k` parameter of the URL's query, if there is one
fn url_key(url: &str) -> Option<&str> {
    let q = url.split_once('?')?.1;
    q.split('#')
        .next()
        .unwrap_or("")
        .split('&')
        .find_map(|kv| kv.strip_prefix("k="))
}

/// Puts the key on this machine's Hysteria auth URL once (restarting Hysteria) and keeps it in
/// `AUTH_KEY_FILE`, where `/hy2/auth` reads it. If Hysteria does not start with it, the old config comes
/// back and no key is asked for. Blocking; an error leaves things as they were and is tried again later.
pub fn ensure_auth_key() -> Result<(), String> {
    let paths = KeyPaths {
        conf: HY2_CONF,
        key: AUTH_KEY_FILE,
        mark: KEYLESS_MARK,
    };
    apply_auth_key(&paths, &crate::util::rand_token(48), &running, &restart)
}

struct KeyPaths<'a> {
    conf: &'a str,
    key: &'a str,
    mark: &'a str,
}

/// `ensure_auth_key` with its files and its service as arguments. The key file is written (atomically,
/// 0600) before Hysteria's config, so a Hysteria restarted with the key is never refused by `/hy2/auth`.
fn apply_auth_key(
    p: &KeyPaths,
    fresh: &str,
    running: &dyn Fn() -> bool,
    restart: &dyn Fn() -> Result<bool, String>,
) -> Result<(), String> {
    let t = match std::fs::read_to_string(p.conf) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{}: {}", p.conf, e)),
    };
    let Some((new, key)) = with_auth_key(&t, fresh) else {
        return Ok(());
    };
    let save_key = |k: &str| {
        crate::util::write_private(p.key, k).map_err(|e| format!("cannot keep the auth key: {}", e))
    };
    let keyless = |on: bool| set_keyless(p.mark, on).map_err(|e| format!("{}: {}", p.mark, e));
    if new == t {
        // the config already carries a key: the file must know it
        if key_in(p.key).as_deref() != Some(key.as_str()) {
            save_key(&key)?;
        }
        return keyless(false);
    }
    save_key(&key)?;
    match starts_with(p.conf, &t, &new, running, restart) {
        Ok(true) => {
            keyless(false)?;
            eprintln!("hysteria2: its login check now carries a key only this server knows");
            Ok(())
        }
        other => {
            // the config without the key is back: the key must not be asked for (keyless first, or nobody could log in)
            keyless(true)?;
            remove_if_present(p.key).map_err(|e| format!("{}: {}", p.key, e))?;
            eprintln!("hysteria2: it did not start with the auth key, the previous config is back");
            other.map(|_| ())
        }
    }
}

/// 3.85.2: what a node gets instead of an account's code, for Hysteria2 links from before 3.51 that carry the code as
/// their password. The code opens the whole account (subscription, app, every config), so it never leaves the panel:
/// the node keeps this one-way digest and checks a login's password against it (`allowed_name`).
pub fn code_key(code: &str) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "c:{}",
        hex::encode(Sha256::digest(
            format!("kanki-hy2-code|{}", code).as_bytes()
        ))
    )
}

/// The user a Hysteria2 login's password names on this server: a derived password as it is, or a code from a
/// link made before 3.51 through its digest. A password that is itself in the digest form is never taken.
pub fn allowed_name(allowed: &HashMap<String, String>, auth: &str) -> Option<String> {
    if auth.is_empty() || auth.starts_with("c:") {
        return None;
    }
    allowed
        .get(auth)
        .or_else(|| allowed.get(&code_key(auth)))
        .cloned()
}

/// The Hysteria2 password of an account: made from its subscription code but not the code itself, so a shared
/// hysteria2:// link does not open the subscription (and every other config) of its owner
pub fn user_pass(code: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(format!("kanki-hy2|{}", code).as_bytes()))[..32].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_acl_is_added_or_widened_never_doubled() {
        let base = "listen: :8443\nauth:\n  type: http\n";
        let a = with_acl(base).unwrap();
        assert!(a.contains("reject(169.254.0.0/16)") && a.contains("reject(10.0.0.0/8)"));
        assert_eq!(with_acl(&a), None);
        for o in OLD_ACLS {
            let old = format!("{}{}", base, o);
            let w = with_acl(&old).unwrap();
            assert_eq!(w.matches("acl:").count(), 1);
            assert_eq!(w, format!("{}{}", base, ACL));
            assert_eq!(with_acl(&w), None);
        }
        for net in ["::/128", "ff00::/8", "192.168.0.0/16"] {
            assert!(ACL.contains(&format!("reject({})", net)), "{}", net);
        }
        // Go reads ::ffff:0:0/96 as every IPv4 address: it must never be refused
        assert!(!ACL.contains("::ffff:0:0"));
        // the admin's own ACL stays
        assert_eq!(with_acl("acl:\n  inline:\n    - direct(all)\n"), None);
    }

    #[test]
    fn the_auth_url_gets_a_key_once() {
        let conf = "listen: :8443\nauth:\n  type: http\n  http:\n    url: http://127.0.0.1:2096/hy2/auth\ntrafficStats:\n  listen: 127.0.0.1:9999\n";
        let key = "a".repeat(48);
        let (new, k) = with_auth_key(conf, &key).unwrap();
        assert_eq!(k, key);
        assert!(new.contains(&format!(
            "    url: http://127.0.0.1:2096/hy2/auth?k={}\n",
            key
        )));
        assert_eq!(new.replace(&format!("?k={}", key), ""), conf);
        // a second time: the key already there is kept, nothing changes
        let (again, k2) = with_auth_key(&new, &"b".repeat(48)).unwrap();
        assert_eq!((again.as_str(), k2.as_str()), (new.as_str(), key.as_str()));
        // no such URL (no Hysteria, or an auth somebody else wrote): left alone
        assert!(with_auth_key("auth:\n  type: password\n  password: x\n", &key).is_none());
        assert!(
            with_auth_key("auth:\n  http:\n    url: https://example.net/auth\n", &key).is_none()
        );
        // a key too short to be ours is not trusted
        assert!(with_auth_key("    url: http://127.0.0.1:1/hy2/auth?k=short\n", &key).is_none());
    }

    #[test]
    fn a_quoted_commented_or_queried_auth_url_gets_its_key_right() {
        let key = "c".repeat(48);
        // quoted, with a comment after it
        let q = "auth:\n  http:\n    url: \"http://127.0.0.1:2096/hy2/auth\" # kanki\n";
        let (new, k) = with_auth_key(q, &key).unwrap();
        assert_eq!(k, key);
        assert_eq!(
            new,
            format!(
                "auth:\n  http:\n    url: \"http://127.0.0.1:2096/hy2/auth?k={}\" # kanki\n",
                key
            )
        );
        let s1 = "    url: 'http://127.0.0.1:2096/hy2/auth'\n";
        assert_eq!(
            with_auth_key(s1, &key).unwrap().0,
            format!("    url: 'http://127.0.0.1:2096/hy2/auth?k={}'\n", key)
        );
        // bare with a comment: the key goes in the URL, never after the comment
        let c = "    url: http://127.0.0.1:2096/hy2/auth   # login check\n";
        assert_eq!(
            with_auth_key(c, &key).unwrap().0,
            format!(
                "    url: http://127.0.0.1:2096/hy2/auth?k={}   # login check\n",
                key
            )
        );
        // a query of its own: `&k=`; a key already in a query is found and kept
        let qq = "    url: http://127.0.0.1:2096/hy2/auth?node=a\n";
        let (n2, _) = with_auth_key(qq, &key).unwrap();
        assert_eq!(
            n2,
            format!("    url: http://127.0.0.1:2096/hy2/auth?node=a&k={}\n", key)
        );
        let (n3, k3) = with_auth_key(&n2, &"d".repeat(48)).unwrap();
        assert_eq!((n3.as_str(), k3.as_str()), (n2.as_str(), key.as_str()));
        // `/hy2/auth` only in the query, or a commented-out line, is not ours
        assert!(with_auth_key("    url: http://127.0.0.1:2096/x?next=/hy2/auth\n", &key).is_none());
        assert!(with_auth_key("    # url: http://127.0.0.1:2096/hy2/auth\n", &key).is_none());
        // a broken quote is left alone
        assert!(with_auth_key("    url: \"http://127.0.0.1:2096/hy2/auth\n", &key).is_none());
    }

    fn key_dir() -> (std::path::PathBuf, String, String, String) {
        let d = std::env::temp_dir().join(format!("kanki-hy2key-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&d).unwrap();
        let f = |n: &str| d.join(n).to_str().unwrap().to_string();
        let (c, k, m) = (f("config.yaml"), f("hy2-auth.key"), f("keyless"));
        (d, c, k, m)
    }

    const CONF0: &str = "auth:\n  type: http\n  http:\n    url: http://127.0.0.1:2096/hy2/auth\n";

    #[test]
    fn the_key_file_is_written_before_the_restart_and_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let (d, conf, key, mark) = key_dir();
        std::fs::write(&conf, CONF0).unwrap();
        std::fs::write(&mark, "old").unwrap();
        let fresh = "e".repeat(48);
        let p = KeyPaths {
            conf: &conf,
            key: &key,
            mark: &mark,
        };
        // when Hysteria restarts, the key it will send is already in the file `/hy2/auth` reads
        let seen = std::cell::RefCell::new(None);
        let restart = || {
            *seen.borrow_mut() = key_in(&key);
            Ok(true)
        };
        apply_auth_key(&p, &fresh, &|| true, &restart).unwrap();
        assert_eq!(seen.borrow().as_deref(), Some(fresh.as_str()));
        assert_eq!(
            std::fs::metadata(&key).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(std::fs::read_to_string(&conf)
            .unwrap()
            .contains(&format!("?k={}", fresh)));
        assert!(!std::path::Path::new(&mark).exists());
        // the second run changes nothing and restarts nothing
        apply_auth_key(&p, &"f".repeat(48), &|| true, &|| panic!("no restart")).unwrap();
        assert_eq!(key_in(&key), Some(fresh));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_hysteria_that_does_not_start_with_the_key_gets_its_old_config_and_no_key_is_asked() {
        let (d, conf, key, mark) = key_dir();
        std::fs::write(&conf, CONF0).unwrap();
        let p = KeyPaths {
            conf: &conf,
            key: &key,
            mark: &mark,
        };
        // it runs with the old config only
        let restart = || Ok(std::fs::read_to_string(&conf).unwrap() == CONF0);
        apply_auth_key(&p, &"g".repeat(48), &|| true, &restart).unwrap();
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), CONF0);
        assert_eq!(key_in(&key), None);
        assert!(std::path::Path::new(&mark).exists());
        // a restart that fails is an error (tried again), with the old config back as well
        std::fs::remove_file(&mark).unwrap();
        let r = apply_auth_key(&p, &"h".repeat(48), &|| true, &|| {
            Err("systemctl: no".into())
        });
        assert!(r.is_err());
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), CONF0);
        assert_eq!(key_in(&key), None);
        assert!(std::path::Path::new(&mark).exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_key_file_that_cannot_be_written_leaves_hysteria_untouched() {
        let (d, conf, _, mark) = key_dir();
        std::fs::write(&conf, CONF0).unwrap();
        let bad = d.join("missing-dir").join("hy2-auth.key");
        let p = KeyPaths {
            conf: &conf,
            key: bad.to_str().unwrap(),
            mark: &mark,
        };
        let key = "i".repeat(48);
        let r = apply_auth_key(&p, &key, &|| true, &|| panic!("no restart"));
        assert!(r.unwrap_err().contains("auth key"));
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), CONF0);
        // no Hysteria here: nothing to do
        std::fs::remove_file(&conf).unwrap();
        assert!(apply_auth_key(&p, &key, &|| true, &|| panic!("no restart")).is_ok());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_config_hysteria_does_not_take_never_stays() {
        let (d, path, _, _) = key_dir();
        std::fs::write(&path, "old").unwrap();
        let now = || std::fs::read_to_string(&path).unwrap();
        let runs_with = |good: &'static str| {
            let path = path.clone();
            move || -> Result<bool, String> {
                Ok(std::fs::read_to_string(&path).unwrap().contains(good))
            }
        };
        assert!(starts_with(&path, "old", "new 1", &|| true, &runs_with("new")).unwrap());
        assert_eq!(now(), "new 1");
        assert!(!starts_with(&path, "old", "new 2", &|| true, &runs_with("old")).unwrap());
        assert_eq!(now(), "old");
        // it was not running: nothing is started, the config waits for its next start
        assert!(starts_with(&path, "old", "new 3", &|| false, &|| panic!("no restart")).unwrap());
        assert_eq!(now(), "new 3");
        // it starts with neither
        let e = starts_with(&path, "old", "new 4", &|| true, &|| Ok(false)).unwrap_err();
        assert!(e.contains("previous config either"), "{}", e);
        assert_eq!(now(), "old");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_certificate_is_known_by_its_fingerprint() {
        let pem = "-----BEGIN CERTIFICATE-----\naGVs\nbG8=\n-----END CERTIFICATE-----\n-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
        assert_eq!(
            cert_pin(pem).as_deref(),
            Some("2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824")
        );
        assert_eq!(cert_pin("nothing"), None);
    }

    #[test]
    fn its_own_api_is_found_in_the_config() {
        let c = "listen: :8443\ntrafficStats:\n  listen: 127.0.0.1:9999\n  secret: x\nacl:\n  inline: []\n";
        assert_eq!(api_addr(c), Some(([127, 0, 0, 1], 9999).into()));
        assert_eq!(api_addr("listen: :8443\n"), None);
        assert_eq!(
            api_addr("trafficStats:\n  secret: x\nother:\n  listen: 1.1.1.1:1\n"),
            None
        );
    }
}
