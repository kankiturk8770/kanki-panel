//! Hysteria2: traffic stats API (auth is handled over HTTP in api.rs)
use std::collections::HashMap;

/// The local Hysteria2 stats API: one shared client with a short timeout, so a Hysteria that hangs
/// cannot hold the sync round (traffic, limits and the online list of every server)
fn client() -> &'static reqwest::Client {
    static C: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap_or_default()
    })
}

/// Per-user traffic since last call (clear=1)
pub async fn traffic(port: &str, secret: &str) -> HashMap<String, (i64, i64)> {
    let mut m = HashMap::new();
    if port.is_empty() {
        return m;
    }
    let url = format!("http://127.0.0.1:{}/traffic?clear=1", port);
    if let Ok(r) = client()
        .get(&url)
        .header("Authorization", secret)
        .send()
        .await
    {
        if let Ok(v) = r.json::<serde_json::Value>().await {
            if let Some(o) = v.as_object() {
                for (k, x) in o {
                    let tx = x.get("tx").and_then(|a| a.as_i64()).unwrap_or(0).max(0);
                    let rx = x.get("rx").and_then(|a| a.as_i64()).unwrap_or(0).max(0);
                    m.insert(k.clone(), (rx, tx));
                }
            }
        }
    }
    m
}

/// Ends the live connections of these users at once (Hysteria's `POST /kick`, 3.68): a user who was deleted,
/// disabled, frozen, expired or ran out of data is cut off now, not when their connection drops by itself
pub async fn kick(port: &str, secret: &str, names: &[String]) {
    if port.is_empty() || names.is_empty() {
        return;
    }
    let url = format!("http://127.0.0.1:{}/kick", port);
    match client()
        .post(&url)
        .header("Authorization", secret)
        .json(&names)
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => {}
        Ok(r) => eprintln!(
            "hysteria2: kick of {} users answered {}",
            names.len(),
            r.status()
        ),
        Err(e) => eprintln!(
            "hysteria2: kick of {} users failed: {}",
            names.len(),
            e.without_url()
        ),
    }
}

/// The names that were allowed before and are not any more (the users to kick)
pub fn revoked(before: &HashMap<String, String>, now: &HashMap<String, String>) -> Vec<String> {
    let keep: std::collections::HashSet<&String> = now.values().collect();
    let mut v: Vec<String> = before
        .values()
        .filter(|n| !keep.contains(n))
        .cloned()
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Online connections per user
pub async fn online(port: &str, secret: &str) -> HashMap<String, i64> {
    let mut m = HashMap::new();
    if port.is_empty() {
        return m;
    }
    let url = format!("http://127.0.0.1:{}/online", port);
    if let Ok(r) = client()
        .get(&url)
        .header("Authorization", secret)
        .send()
        .await
    {
        if let Ok(v) = r.json::<HashMap<String, i64>>().await {
            m = v;
        }
    }
    m
}

/// Connections of each user that moved real data (1 KB) lately, from Hysteria's stream list (None =
/// this Hysteria has no stream list). A ping logs in and leaves without moving data, so a ping next to
/// a real session is not a second device.
pub async fn moving(port: &str, secret: &str, now: i64) -> Option<HashMap<String, i64>> {
    if port.is_empty() {
        return None;
    }
    let url = format!("http://127.0.0.1:{}/dump/streams", port);
    let r = client()
        .get(&url)
        .header("Authorization", secret)
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    let body = match crate::util::body_capped(r, MAX_DUMP).await {
        Ok(b) => b,
        Err(e) => {
            eprintln!("hysteria2: the stream list was not read: {}", e);
            return None;
        }
    };
    let v: serde_json::Value = serde_json::from_slice(&body).ok()?;
    Some(note_moving(&stream_bytes(&v)?, now))
}

/// 3.85: the most of Hysteria's stream list that is read (a server with a huge list, or a broken one, never
/// fills the agent's memory), the streams counted from it and the connections remembered
const MAX_DUMP: usize = 16 << 20;
const MAX_STREAMS: usize = 200_000;
const MAX_MOVED: usize = 100_000;

/// Bytes each (user, connection) moved, from a stream list (None = not a stream list); at most `MAX_STREAMS`
/// streams, negative counters read as nothing
fn stream_bytes(v: &serde_json::Value) -> Option<HashMap<(String, u64), i64>> {
    let mut bytes: HashMap<(String, u64), i64> = HashMap::new();
    for s in v.get("streams")?.as_array()?.iter().take(MAX_STREAMS) {
        let (Some(user), Some(conn)) = (s["auth"].as_str(), s["connection"].as_u64()) else {
            continue;
        };
        let b = s["tx"]
            .as_i64()
            .unwrap_or(0)
            .max(0)
            .saturating_add(s["rx"].as_i64().unwrap_or(0).max(0));
        let e = bytes.entry((user.to_string(), conn)).or_default();
        *e = e.saturating_add(b);
    }
    Some(bytes)
}

/// How long a connection that moved data counts as a real one without moving more (an idle device
/// with no stream open)
const MOVED_FOR: i64 = 600;

/// (user, connection) -> when it was last seen moving data; None until a stream list was read
fn moved() -> &'static std::sync::Mutex<Option<HashMap<(String, u64), i64>>> {
    static M: std::sync::Mutex<Option<HashMap<(String, u64), i64>>> = std::sync::Mutex::new(None);
    &M
}

fn note_moving(bytes: &HashMap<(String, u64), i64>, now: i64) -> HashMap<String, i64> {
    let mut g = moved().lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    for (k, b) in bytes {
        if *b >= 1024 || m.contains_key(k) {
            m.insert(k.clone(), now);
        }
    }
    m.retain(|_, t| now - *t < MOVED_FOR);
    // the oldest go first when there are too many
    if m.len() > MAX_MOVED {
        let mut by_age: Vec<i64> = m.values().copied().collect();
        by_age.sort_unstable();
        let cut = by_age[m.len() - MAX_MOVED];
        m.retain(|_, t| *t >= cut);
    }
    count_moving(m, None, now)
}

fn count_moving(
    m: &HashMap<(String, u64), i64>,
    user: Option<&str>,
    now: i64,
) -> HashMap<String, i64> {
    let mut out: HashMap<String, i64> = HashMap::new();
    for ((u, _), t) in m {
        if now - *t < MOVED_FOR && user.is_none_or(|x| x == u) {
            *out.entry(u.clone()).or_default() += 1;
        }
    }
    out
}

/// What the last stream list said about one user (None = no stream list on this Hysteria)
pub fn moving_known(user: &str, now: i64) -> Option<i64> {
    let g = moved().lock().unwrap_or_else(|e| e.into_inner());
    let m = g.as_ref()?;
    Some(
        count_moving(m, Some(user), now)
            .get(user)
            .copied()
            .unwrap_or(0),
    )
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
    let t = match std::fs::read_to_string(HY2_CONF) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            ACL_OFF.store(false, std::sync::atomic::Ordering::Relaxed);
            return Ok(());
        }
        Err(e) => return Err(format!("{}: {}", HY2_CONF, e)),
    };
    let Some(new) = with_acl(&t) else {
        ACL_OFF.store(false, std::sync::atomic::Ordering::Relaxed);
        return Ok(());
    };
    // 3.85.2: after a refused ACL the next try waits (each try restarts Hysteria twice)
    let since = crate::util::now() - ACL_REFUSED_AT.load(std::sync::atomic::Ordering::Relaxed);
    if since < ACL_RETRY_AFTER {
        return Err(String::new());
    }
    let was_active = hy2_active();
    write_conf(HY2_CONF, &new).map_err(|e| format!("the ACL could not be written: {}", e))?;
    restart_hy2("try-restart")?;
    std::thread::sleep(std::time::Duration::from_secs(3));
    if was_active && !hy2_active() {
        // Hysteria does not start with this ACL: the users come first, the old config goes back. 3.85.2: this is
        // not taken as done: the panel shows the server as unsafe (`acl_off`) and the ACL is tried again later
        write_conf(HY2_CONF, &t)
            .map_err(|e| format!("the previous config could not be put back: {}", e))?;
        restart_hy2("restart")?;
        ACL_OFF.store(true, std::sync::atomic::Ordering::Relaxed);
        ACL_REFUSED_AT.store(crate::util::now(), std::sync::atomic::Ordering::Relaxed);
        return Err(format!("it did not start with the ACL, the previous config is back: its users can reach this server's loopback and private networks until it does (tried again in {} minutes)", ACL_RETRY_AFTER / 60));
    }
    ACL_OFF.store(false, std::sync::atomic::Ordering::Relaxed);
    eprintln!(
        "hysteria2: its users can no longer reach this server's loopback or private networks (acl)"
    );
    Ok(())
}

/// The settings this Hysteria did not start with (its config went back): not tried again until they are changed
fn refused() -> &'static std::sync::Mutex<Option<crate::corecfg::Hy2>> {
    static R: std::sync::Mutex<Option<crate::corecfg::Hy2>> = std::sync::Mutex::new(None);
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
/// when they changed, and gets its previous config back when it does not start with them. Blocking.
pub fn settle(c: &crate::corecfg::Hy2) -> Result<(), String> {
    // one at a time: the panel's own round and a request of the panel may meet
    let mut no = refused().lock().unwrap_or_else(|e| e.into_inner());
    if no.as_ref() == Some(c) {
        return Ok(());
    }
    let old = match std::fs::read_to_string(HY2_CONF) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{}: {}", HY2_CONF, e)),
    };
    let Some(new) = c.put_in(&old) else {
        *no = None;
        return Ok(());
    };
    let was_active = hy2_active();
    write_conf(HY2_CONF, &new).map_err(|e| format!("its settings could not be written: {}", e))?;
    restart_hy2("try-restart")?;
    std::thread::sleep(std::time::Duration::from_secs(3));
    if was_active && !hy2_active() {
        write_conf(HY2_CONF, &old)
            .map_err(|e| format!("its previous config could not be put back: {}", e))?;
        restart_hy2("restart")?;
        *no = Some(c.clone());
        return Err("it did not start with its new settings; the previous config is back".into());
    }
    *no = None;
    eprintln!("hysteria2: settings changed");
    Ok(())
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
    ACL_OFF.load(std::sync::atomic::Ordering::Relaxed)
}

/// Hysteria's config: written atomically 0600, then root:hysteria 0640 so the service can read it
fn write_conf(path: &str, text: &str) -> std::io::Result<()> {
    crate::util::write_private(path, text)?;
    crate::util::service_readable(path, "hysteria")
}

fn hy2_active() -> bool {
    match std::process::Command::new("systemctl")
        .args(["is-active", "--quiet", "hysteria-server.service"])
        .status()
    {
        Ok(s) => s.success(),
        Err(e) => {
            eprintln!("hysteria2: systemctl is-active: {}", e);
            false
        }
    }
}

fn restart_hy2(how: &str) -> Result<(), String> {
    match std::process::Command::new("systemctl")
        .args([how, "hysteria-server.service"])
        .status()
    {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("systemctl {} hysteria-server: {}", how, s)),
        Err(e) => Err(format!("systemctl {} hysteria-server: {}", how, e)),
    }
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
    apply_auth_key(
        &paths,
        &crate::util::rand_token(48),
        &hy2_active,
        &|| restart_hy2("try-restart"),
        std::time::Duration::from_secs(3),
    )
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
    active: &dyn Fn() -> bool,
    restart: &dyn Fn() -> Result<(), String>,
    settle: std::time::Duration,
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
    if new == t {
        // the config already carries a key: the file must know it
        if key_in(p.key).as_deref() != Some(key.as_str()) {
            save_key(&key)?;
        }
        return set_keyless(p.mark, false).map_err(|e| format!("{}: {}", p.mark, e));
    }
    let was_active = active();
    save_key(&key)?;
    if let Err(e) = write_conf(p.conf, &new) {
        // nothing changed for Hysteria: the key it does not send must not be asked for either
        remove_if_present(p.key).map_err(|e2| {
            format!(
                "cannot write its config ({}) nor remove the new key: {}",
                e, e2
            )
        })?;
        return Err(format!("cannot write its config: {}", e));
    }
    let restarted = restart();
    std::thread::sleep(settle);
    if restarted.is_err() || (was_active && !active()) {
        write_conf(p.conf, &t)
            .map_err(|e| format!("cannot put its previous config back: {}", e))?;
        // keyless first, then the key goes: `/hy2/auth` never refuses the old Hysteria in between
        set_keyless(p.mark, true).map_err(|e| format!("{}: {}", p.mark, e))?;
        remove_if_present(p.key).map_err(|e| format!("{}: {}", p.key, e))?;
        let back = restart();
        eprintln!("hysteria2: it did not start with the auth key, the previous config is back");
        restarted?;
        return back;
    }
    set_keyless(p.mark, false).map_err(|e| format!("{}: {}", p.mark, e))?;
    eprintln!("hysteria2: its login check now carries a key only this server knows");
    Ok(())
}

/// The Hysteria2 password of an account: made from its subscription code but not the code itself, so a shared
/// hysteria2:// link does not open the subscription (and every other config) of its owner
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

pub fn user_pass(code: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(format!("kanki-hy2|{}", code).as_bytes()))[..32].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_users_that_left_are_kicked() {
        let m = |v: &[(&str, &str)]| {
            v.iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect::<HashMap<_, _>>()
        };
        let before = m(&[("p1", "ali"), ("p2", "sara"), ("p3", "reza")]);
        // sara's password changed (still allowed), reza was disabled
        let now = m(&[("p1", "ali"), ("p9", "sara")]);
        assert_eq!(revoked(&before, &now), vec!["reza".to_string()]);
        assert!(revoked(&now, &now).is_empty());
    }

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
            Ok(())
        };
        apply_auth_key(&p, &fresh, &|| true, &restart, std::time::Duration::ZERO).unwrap();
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
        apply_auth_key(
            &p,
            &"f".repeat(48),
            &|| true,
            &|| panic!("no restart"),
            std::time::Duration::ZERO,
        )
        .unwrap();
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
        let up = std::cell::Cell::new(true);
        let restart = || {
            up.set(false);
            Ok(())
        };
        apply_auth_key(
            &p,
            &"g".repeat(48),
            &|| up.get(),
            &restart,
            std::time::Duration::ZERO,
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), CONF0);
        assert_eq!(key_in(&key), None);
        assert!(std::path::Path::new(&mark).exists());
        // a restart that fails is an error (tried again), with the old config back as well
        std::fs::remove_file(&mark).unwrap();
        let r = apply_auth_key(
            &p,
            &"h".repeat(48),
            &|| true,
            &|| Err("systemctl: no".into()),
            std::time::Duration::ZERO,
        );
        assert!(r.is_err());
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), CONF0);
        assert_eq!(key_in(&key), None);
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
        let r = apply_auth_key(
            &p,
            &"i".repeat(48),
            &|| true,
            &|| panic!("no restart"),
            std::time::Duration::ZERO,
        );
        assert!(r.unwrap_err().contains("auth key"));
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), CONF0);
        // no Hysteria here: nothing to do
        std::fs::remove_file(&conf).unwrap();
        assert!(apply_auth_key(
            &p,
            &"i".repeat(48),
            &|| true,
            &|| panic!("no restart"),
            std::time::Duration::ZERO
        )
        .is_ok());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_stream_list_is_read_within_its_limits() {
        let mut streams: Vec<serde_json::Value> = (0..MAX_STREAMS + 10)
            .map(|i| serde_json::json!({ "auth": "hy2cap-u", "connection": i, "tx": 1, "rx": 1 }))
            .collect();
        streams.push(serde_json::json!({ "auth": "hy2cap-neg", "connection": 1, "tx": -5000, "rx": i64::MAX }));
        streams
            .push(serde_json::json!({ "auth": "hy2cap-neg", "connection": 1, "tx": 10, "rx": 10 }));
        let b =
            stream_bytes(&serde_json::json!({ "streams": streams[MAX_STREAMS - 2..].to_vec() }))
                .unwrap();
        // a negative counter is nothing, a huge one does not wrap around
        assert_eq!(b.get(&("hy2cap-neg".to_string(), 1)), Some(&i64::MAX));
        let all = stream_bytes(&serde_json::json!({ "streams": streams })).unwrap();
        assert_eq!(all.len(), MAX_STREAMS);
        assert!(stream_bytes(&serde_json::json!({ "nope": [] })).is_none());
    }

    #[test]
    fn only_connections_that_moved_data_are_devices() {
        let mut b: HashMap<(String, u64), i64> = HashMap::new();
        // a real session and a ping of the same user
        b.insert(("hy2test-u".into(), 1), 50_000);
        b.insert(("hy2test-u".into(), 2), 200);
        assert_eq!(note_moving(&b, 1000).get("hy2test-u"), Some(&1));
        // the real one stays counted while it is idle (no stream open)
        assert_eq!(moving_known("hy2test-u", 1100), Some(1));
        assert_eq!(moving_known("hy2test-nobody", 1100), Some(0));
    }
}
