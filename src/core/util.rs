//! Shared helpers: time, random, hashing, TOTP, CIDR, encoding, QR
use axum::http::HeaderMap;
use hmac::{Hmac, Mac};
use rand::Rng;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn rand_token(len: usize) -> String {
    const C: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut r = rand::thread_rng();
    (0..len)
        .map(|_| C[r.gen_range(0..C.len())] as char)
        .collect()
}

pub fn rand_digits(len: usize) -> String {
    let mut r = rand::thread_rng();
    let mut s = String::new();
    s.push(char::from(b'1' + r.gen_range(0..9u8)));
    for _ in 1..len {
        s.push(char::from(b'0' + r.gen_range(0..10u8)));
    }
    s
}

pub fn sha256_hex(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())
}

/// Constant-time string compare
pub fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut d = 0u8;
    for i in 0..a.len() {
        d |= a[i] ^ b[i];
    }
    d == 0
}

/// PBKDF2-HMAC-SHA256 iterations of new hashes (3.68; OWASP's figure for SHA-256). Older hashes (120 000) still
/// open and are rewritten with this count at the next login.
pub const PBKDF2_ITERS: u32 = 600_000;
/// Fewer iterations than this are not accepted at all (a stored hash someone weakened)
const PBKDF2_MIN: u32 = 100_000;
const PBKDF2_MAX: u32 = 10_000_000;

/// "pbkdf2$<iters>$<salt>$<hex>" with `ring`'s PBKDF2 (audited, constant-time check)
pub fn hash_password(pass: &str) -> String {
    let salt = rand_token(16);
    let mut out = [0u8; 32];
    let iters = std::num::NonZeroU32::new(PBKDF2_ITERS).unwrap_or(std::num::NonZeroU32::MIN);
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        iters,
        salt.as_bytes(),
        pass.as_bytes(),
        &mut out,
    );
    format!("pbkdf2${}${}${}", PBKDF2_ITERS, salt, hex::encode(out))
}

/// Whether `pass` opens `stored`. The salted SHA-256 of before 3.13 ("salt$sha256") is still recognised so its
/// admin can log in once; the login then replaces it (`needs_rehash`).
pub fn check_password(stored: &str, pass: &str) -> bool {
    if let Some(rest) = stored.strip_prefix("pbkdf2$") {
        let parts: Vec<&str> = rest.splitn(3, '$').collect();
        if parts.len() != 3 {
            return false;
        }
        let Some(iters) = parts[0]
            .parse::<u32>()
            .ok()
            .filter(|i| (PBKDF2_MIN..=PBKDF2_MAX).contains(i))
            .and_then(std::num::NonZeroU32::new)
        else {
            return false;
        };
        let Ok(want) = hex::decode(parts[2]) else {
            return false;
        };
        return ring::pbkdf2::verify(
            ring::pbkdf2::PBKDF2_HMAC_SHA256,
            iters,
            parts[1].as_bytes(),
            pass.as_bytes(),
            &want,
        )
        .is_ok();
    }
    match stored.split_once('$') {
        Some((salt, h)) => ct_eq(&sha256_hex(&format!("{}{}", salt, pass)), h),
        None => false,
    }
}

pub fn is_legacy_hash(stored: &str) -> bool {
    !stored.starts_with("pbkdf2$")
}

/// The hash is older or weaker than what `hash_password` makes now: rewrite it at this login
pub fn needs_rehash(stored: &str) -> bool {
    is_legacy_hash(stored)
        || stored
            .strip_prefix("pbkdf2$")
            .and_then(|r| r.split('$').next())
            .and_then(|i| i.parse::<u32>().ok())
            .map(|i| i < PBKDF2_ITERS)
            .unwrap_or(true)
}

// ---------------------------------------------------------------- TOTP (RFC 6238)
const B32: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn base32_encode(data: &[u8]) -> String {
    let mut out = String::new();
    let mut buf: u32 = 0;
    let mut bits = 0;
    for &b in data {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            out.push(B32[((buf >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(B32[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

pub fn base32_decode(s: &str) -> Vec<u8> {
    let mut out = vec![];
    let mut buf: u32 = 0;
    let mut bits = 0;
    for c in s.chars().filter(|c| !c.is_whitespace() && *c != '=') {
        let Some(v) = B32
            .iter()
            .position(|x| *x as char == c.to_ascii_uppercase())
        else {
            continue;
        };
        buf = (buf << 5) | v as u32;
        bits += 5;
        if bits >= 8 {
            out.push(((buf >> (bits - 8)) & 0xff) as u8);
            bits -= 8;
        }
    }
    out
}

pub fn totp_secret() -> String {
    let mut r = rand::thread_rng();
    let bytes: Vec<u8> = (0..20).map(|_| r.gen::<u8>()).collect();
    base32_encode(&bytes)
}

fn hotp(key: &[u8], counter: u64) -> u32 {
    type H = Hmac<sha1::Sha1>;
    let Ok(mut m) = <H as Mac>::new_from_slice(key) else {
        return 0;
    };
    m.update(&counter.to_be_bytes());
    let r = m.finalize().into_bytes();
    let off = (r[19] & 0x0f) as usize;
    let bin = ((r[off] as u32 & 0x7f) << 24)
        | ((r[off + 1] as u32) << 16)
        | ((r[off + 2] as u32) << 8)
        | r[off + 3] as u32;
    bin % 1_000_000
}

/// The 30s step `code` belongs to (the step of `at`, or one either side), None when it is wrong.
/// A caller that remembers the last step it accepted can refuse the same code a second time.
pub fn totp_step(secret_b32: &str, code: &str, at: i64) -> Option<u64> {
    let code = code.trim();
    if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let key = base32_decode(secret_b32);
    if key.is_empty() {
        return None;
    }
    let step = (at.max(0) / 30) as u64;
    [step.saturating_sub(1), step, step + 1]
        .into_iter()
        .find(|s| ct_eq(&format!("{:06}", hotp(&key, *s)), code))
}

// ---------------------------------------------------------------- network helpers
/// Real client IP. The panel only listens on 127.0.0.1 behind Caddy, which sets X-Forwarded-For.
/// Only the rightmost hop counts (the one Caddy or the Iran relay appended; anything a client wrote before it is
/// ignored), and only when it is an address. 3.68: no header (or garbage) is "0.0.0.0", one shared bucket of the
/// limits, never 127.0.0.1 (which looked like this machine itself).
pub fn client_ip(h: &HeaderMap) -> String {
    // the last header too: a client's own X-Forwarded-For line comes before the one the proxy adds
    h.get_all("x-forwarded-for")
        .iter()
        .next_back()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next_back())
        .and_then(|s| s.trim().parse::<IpAddr>().ok())
        .map(|ip| match ip {
            IpAddr::V6(v) => v
                .to_ipv4_mapped()
                .map(IpAddr::V4)
                .unwrap_or(IpAddr::V6(v))
                .to_string(),
            v4 => v4.to_string(),
        })
        .unwrap_or_else(|| "0.0.0.0".into())
}

/// 3.85.2: the key a rate limit counts an address under. One IPv6 customer holds a whole /64 (2^64 addresses), so
/// an IPv6 address counts as its /64; IPv4 (and IPv4-mapped IPv6) as itself; anything else as it is.
pub fn limit_key(key: &str) -> String {
    match key.trim().parse::<IpAddr>() {
        Ok(IpAddr::V6(v)) => match v.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let s = v.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
        },
        Ok(v4) => v4.to_string(),
        Err(_) => key.to_string(),
    }
}

pub fn user_agent(h: &HeaderMap) -> String {
    h.get("user-agent")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .chars()
        .take(200)
        .collect()
}

/// An IPv4-mapped IPv6 address (`::ffff:1.2.3.4`) as the IPv4 address it is
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v) => v.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v)),
        v4 => v4,
    }
}

/// `ip` is inside `cidr` (an address alone is one host). A prefix that is not a number or is too long for the
/// family matches nothing (it never widens to the whole internet); IPv4-mapped addresses count as IPv4.
pub fn in_cidr(ip: &str, cidr: &str) -> bool {
    let Ok(ip) = ip.trim().parse::<IpAddr>() else {
        return false;
    };
    let c = cidr.trim();
    if c.is_empty() {
        return false;
    }
    let (a, bits) = match c.split_once('/') {
        Some((a, b)) => match b.trim().parse::<u32>() {
            Ok(n) => (a.trim(), Some(n)),
            Err(_) => return false,
        },
        None => (c, None),
    };
    let Ok(net) = a.parse::<IpAddr>() else {
        return false;
    };
    // a mapped network keeps its prefix in IPv4 terms (::ffff:10.0.0.0/104 is 10.0.0.0/8)
    let bits = match (net, bits) {
        (IpAddr::V6(v), Some(b)) if v.to_ipv4_mapped().is_some() => match b.checked_sub(96) {
            Some(b) => Some(b),
            None => return false,
        },
        _ => bits,
    };
    match (canonical(ip), canonical(net)) {
        (IpAddr::V4(x), IpAddr::V4(n)) => {
            let b = bits.unwrap_or(32);
            if b > 32 {
                return false;
            }
            if b == 0 {
                return true;
            }
            let m = u32::MAX << (32 - b);
            (u32::from(x) & m) == (u32::from(n) & m)
        }
        (IpAddr::V6(x), IpAddr::V6(n)) => {
            let b = bits.unwrap_or(128);
            if b > 128 {
                return false;
            }
            if b == 0 {
                return true;
            }
            let m = u128::MAX << (128 - b);
            (u128::from(x) & m) == (u128::from(n) & m)
        }
        _ => false,
    }
}

/// An address list as the IP policy keeps it (addresses or CIDR networks, by commas or lines): each entry must
/// be one, or the list is refused with the first that is not
pub fn valid_cidr_list(list: &str) -> Result<(), String> {
    for c in list
        .lines()
        .flat_map(|l| l.split(','))
        .map(|c| c.trim())
        .filter(|c| !c.is_empty())
    {
        let (a, bits) = match c.split_once('/') {
            Some((a, b)) => (
                a.trim(),
                Some(
                    b.trim()
                        .parse::<u32>()
                        .map_err(|_| format!("{}: not a network", c))?,
                ),
            ),
            None => (c, None),
        };
        let max = match a
            .parse::<IpAddr>()
            .map_err(|_| format!("{}: not an address", c))?
        {
            IpAddr::V4(_) => 32,
            IpAddr::V6(_) => 128,
        };
        if bits.is_some_and(|b| b > max) {
            return Err(format!("{}: the prefix is longer than the address", c));
        }
    }
    Ok(())
}

pub fn in_any(ip: &str, list: &str) -> bool {
    list.lines()
        .flat_map(|l| l.split(','))
        .any(|c| in_cidr(ip, c))
}

// ---------------------------------------------------------------- formatting
pub fn iso(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let (y, mo, d, h, mi, se) = civil(ts);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, mo, d, h, mi, se)
}

pub fn stamp(ts: i64) -> String {
    let (y, mo, d, h, mi, se) = civil(ts);
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", y, mo, d, h, mi, se)
}

/// Unix time -> UTC (year, month, day, hour, minute, second); Howard Hinnant's civil-from-days, exact for every
/// date of the proleptic Gregorian calendar
pub fn civil(ts: i64) -> (i64, u32, u32, u32, u32, u32) {
    let (days, secs) = (ts.div_euclid(86_400), ts.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (
        y,
        m,
        d,
        (secs / 3600) as u32,
        (secs % 3600 / 60) as u32,
        (secs % 60) as u32,
    )
}

/// UTC date and time -> unix time (days-from-civil); None for a day or time that does not exist
pub fn unix_of(y: i64, m: u32, d: u32, h: u32, mi: u32, se: u32) -> Option<i64> {
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let len = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=12).contains(&m) || d == 0 || d > len[(m - 1) as usize] || h > 23 || mi > 59 || se > 60
    {
        return None;
    }
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2.rem_euclid(400);
    let mp = i64::from(if m > 2 { m - 3 } else { m + 9 });
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + i64::from(h) * 3600 + i64::from(mi) * 60 + i64::from(se))
}

pub fn gb(bytes: i64) -> f64 {
    bytes as f64 / 1_073_741_824.0
}

/// KEY=VALUE env file
/// An address on the public internet: not loopback, private (RFC 1918, CGNAT, ULA), link-local (cloud
/// metadata 169.254.169.254), unspecified, multicast, broadcast or reserved. The SSRF guard of every request the
/// panel makes to an address an admin or a client typed (3.68).
pub fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || v.is_multicast()
                || o[0] == 0
                || o[0] >= 240
                || (o[0] == 100 && (o[1] & 0xC0) == 64)
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 198 && (o[1] & 0xFE) == 18))
        }
        IpAddr::V6(v) => {
            if let Some(m) = v.to_ipv4_mapped() {
                return public_ip(IpAddr::V4(m));
            }
            let s = v.segments();
            // NAT64 (64:ff9b::/96 reaches any IPv4 address, private ones too), IPv4-translated (::ffff:0:0:0/96)
            // and the old site-local fec0::/10 are not the public internet either
            let nat64 = s[..6] == [0x64, 0xff9b, 0, 0, 0, 0];
            let translated = s[..6] == [0, 0, 0, 0, 0xffff, 0];
            !(v.is_loopback()
                || v.is_unspecified()
                || v.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] & 0xffc0) == 0xfec0
                || nat64
                || translated)
        }
    }
}

/// `host` (a name or an address) resolves only to public addresses; Err names the reason. With `allow_private`
/// only loopback, link-local, unspecified and multicast are refused (servers of one private network).
pub async fn public_host(
    host: &str,
    port: u16,
    allow_private: bool,
) -> Result<Vec<std::net::SocketAddr>, String> {
    let h = host.trim().trim_start_matches('[').trim_end_matches(']');
    if h.is_empty()
        || h.eq_ignore_ascii_case("localhost")
        || h.to_ascii_lowercase().ends_with(".localhost")
    {
        return Err("that address is this server itself".into());
    }
    let addrs: Vec<std::net::SocketAddr> = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::net::lookup_host((h, port)),
    )
    .await
    .map_err(|_| "the name did not resolve in time".to_string())?
    .map_err(|_| "the name does not resolve".to_string())?
    .collect();
    if addrs.is_empty() {
        return Err("the name does not resolve".into());
    }
    let local = |ip: IpAddr| {
        let ip = match ip {
            IpAddr::V6(v) => v.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v)),
            x => x,
        };
        ip.is_loopback()
            || ip.is_unspecified()
            || ip.is_multicast()
            || match ip {
                IpAddr::V4(v) => v.is_link_local() || v.is_broadcast() || v.octets()[0] == 0,
                IpAddr::V6(v) => (v.segments()[0] & 0xffc0) == 0xfe80,
            }
    };
    for a in &addrs {
        if local(a.ip()) || (!allow_private && !public_ip(a.ip())) {
            return Err(format!("{} is a local or private address", a.ip()));
        }
    }
    Ok(addrs)
}

/// The host and port of an http(s) URL, checked with `public_host`
pub async fn public_url(url: &str, allow_private: bool) -> Result<(), String> {
    let u = reqwest::Url::parse(url.trim()).map_err(|_| "not a valid URL".to_string())?;
    if u.scheme() != "https" && u.scheme() != "http" {
        return Err("only http(s) addresses".into());
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err("an address with a user name is not allowed".into());
    }
    let host = u
        .host_str()
        .ok_or_else(|| "the address has no host".to_string())?;
    let port = u.port_or_known_default().unwrap_or(443);
    public_host(host, port, allow_private).await.map(|_| ())
}

/// A log line with its secrets masked (3.68, `GET /api/logs`): Telegram bot tokens, subscription codes
/// (`kanki-<id>-<code>` keeps `kanki-<id>-`), WireGuard keys and other base64 keys, long hex secrets, the values of
/// `sub=`/`token=`/`key=`/`secret=`/`pass=`/`password=`, a `Bearer` token, and every string of `known` (the
/// panel's own secrets, at least 8 characters).
pub fn redact(line: &str, known: &[String]) -> String {
    let mut out = line.to_string();
    for k in known.iter().filter(|k| k.len() >= 8) {
        if out.contains(k.as_str()) {
            out = out.replace(k.as_str(), "[secret]");
        }
    }
    let word = |c: char| c.is_ascii_alphanumeric() || "_+/=:-.".contains(c);
    let mut res = String::with_capacity(out.len());
    let mut bearer = false;
    let mut i = 0;
    let b: Vec<char> = out.chars().collect();
    while i < b.len() {
        if !word(b[i]) {
            res.push(b[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && word(b[i]) {
            i += 1;
        }
        let w: String = b[start..i].iter().collect();
        let masked = if bearer {
            "[secret]".to_string()
        } else {
            redact_word(&w)
        };
        bearer = w.eq_ignore_ascii_case("bearer");
        res.push_str(&masked);
    }
    res
}

fn redact_word(w: &str) -> String {
    // a path or URL: each segment on its own, and what follows /sub/, /sub/h/ (a subscription code in any form) and
    // the token of a /bot<id>:<token>/ API path
    if w.contains('/') {
        let segs: Vec<&str> = w.split('/').collect();
        let mut out: Vec<String> = Vec::with_capacity(segs.len());
        for (i, seg) in segs.iter().enumerate() {
            let prev = |n: usize| i.checked_sub(n).map(|j| segs[j]).unwrap_or("");
            let code_after_sub =
                (prev(1) == "sub" && *seg != "h") || (prev(1) == "h" && prev(2) == "sub");
            let bot = seg
                .strip_prefix("bot")
                .and_then(|r| r.split_once(':'))
                .filter(|(id, _)| !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()));
            out.push(if code_after_sub && !seg.is_empty() {
                // `kanki-<id>-` stays readable, the code goes
                match seg.rsplit_once('-') {
                    Some((head, _)) if head.contains('-') => format!("{}-[secret]", head),
                    _ => "[secret]".to_string(),
                }
            } else if let Some((id, k)) = bot {
                if k.is_empty() {
                    seg.to_string()
                } else {
                    format!("bot{}:[secret]", id)
                }
            } else if seg.is_empty() {
                String::new()
            } else {
                redact_word(seg)
            });
        }
        return out.join("/");
    }
    // key=value: the value of a secret-looking key, otherwise each side on its own
    if let Some((k, v)) = w
        .split_once('=')
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
    {
        let kl = k.to_ascii_lowercase();
        if [
            "sub",
            "token",
            "key",
            "secret",
            "pass",
            "password",
            "psk",
            "privatekey",
            "auth",
            "code",
        ]
        .iter()
        .any(|x| kl.ends_with(x))
        {
            return format!("{}=[secret]", k);
        }
        return format!("{}={}", redact_word(k), redact_word(v));
    }
    // a Telegram bot token: <digits>:<35 characters>
    if let Some((id, rest)) = w.split_once(':') {
        if (6..=12).contains(&id.len())
            && id.bytes().all(|c| c.is_ascii_digit())
            && rest.len() >= 30
        {
            return format!("{}:[secret]", id);
        }
    }
    // a subscription code: <letters>-<digits>-<code>
    let parts: Vec<&str> = w.splitn(3, '-').collect();
    if parts.len() == 3
        && (2..=12).contains(&parts[0].len())
        && parts[0].bytes().all(|c| c.is_ascii_alphabetic())
        && !parts[1].is_empty()
        && parts[1].bytes().all(|c| c.is_ascii_digit())
        && parts[2].len() >= 4
        && parts[2].bytes().all(|c| c.is_ascii_alphanumeric())
    {
        return format!("{}-{}-[secret]", parts[0], parts[1]);
    }
    // WireGuard / base64 keys (44 with '='), long base64 or hex secrets
    let b64 = w.len() >= 40
        && w.bytes().all(|c| {
            c.is_ascii_alphanumeric()
                || c == b'+'
                || c == b'/'
                || c == b'='
                || c == b'-'
                || c == b'_'
        });
    let hex = w.len() >= 32 && w.bytes().all(|c| c.is_ascii_hexdigit());
    let mixed = w.bytes().any(|c| c.is_ascii_digit()) && w.bytes().any(|c| c.is_ascii_alphabetic());
    if hex || (b64 && mixed) {
        return "[secret]".into();
    }
    w.to_string()
}

/// An exclusive `flock` on a lock file of its own (0600), held until dropped: one read-change-write of a shared file
/// at a time across processes (the panel, a CLI command, the node, the tunnel agent)
pub struct ExLock(std::fs::File);

impl ExLock {
    /// Waits for the lock on `path` (made when missing)
    pub fn take(path: &str) -> std::io::Result<ExLock> {
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::io::AsRawFd;
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(path)?;
        // SAFETY: the descriptor belongs to `f`, which the guard keeps open until it unlocks it
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(ExLock(f))
    }
}

impl Drop for ExLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        // SAFETY: the file is open; closing it right after would drop the lock as well
        if unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) } != 0 {
            eprintln!(
                "a file lock could not be released: {}",
                std::io::Error::last_os_error()
            );
        }
    }
}

/// Writes `text` to `path` readable by its owner only (0600): a temp file in the same directory (made 0600 before
/// a byte is written), fsync, then rename over the old file, so a reader never sees half a file and a crash never
/// leaves an empty one.
pub fn write_private(path: &str, text: &str) -> std::io::Result<()> {
    write_private_bytes(path, text.as_bytes())
}

pub fn write_private_bytes(path: &str, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let p = std::path::Path::new(path);
    // the file keeps its owner (Hysteria's config belongs to the `hysteria` user, which must still read it)
    let owner = std::fs::metadata(p).ok().map(|m| (m.uid(), m.gid()));
    let dir = p
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = dir.join(format!(
        ".{}.{}.{}.tmp",
        name,
        std::process::id(),
        rand_token(6)
    ));
    let res = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        if let Some((u, g)) = owner {
            std::os::unix::fs::fchown(&f, Some(u), Some(g))?;
        }
        f.write_all(data)?;
        f.sync_all()?;
        std::fs::rename(&tmp, p)?;
        if let Ok(d) = std::fs::File::open(dir) {
            d.sync_all()?;
        }
        Ok(())
    })();
    if res.is_err() {
        if let Err(e) = std::fs::remove_file(&tmp) {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("could not remove {}: {}", tmp.display(), e);
            }
        }
    }
    res
}

/// Overwrites a file with zeros (synced) before removing it: a snapshot of the database or a key never stays
/// readable in free blocks of the data folder as long as the filesystem writes in place
pub fn shred_remove(path: &str) -> std::io::Result<()> {
    use std::io::Write;
    let len = match std::fs::metadata(path) {
        Ok(m) => m.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    {
        let mut f = std::fs::OpenOptions::new().write(true).open(path)?;
        let zero = vec![0u8; 64 << 10];
        let mut left = len;
        while left > 0 {
            let n = left.min(zero.len() as u64) as usize;
            f.write_all(&zero[..n])?;
            left -= n as u64;
        }
        f.sync_all()?;
    }
    std::fs::remove_file(path)
}

/// The id of a system group (None when there is no such group)
pub fn gid_of(group: &str) -> Option<u32> {
    let c = std::ffi::CString::new(group).ok()?;
    let mut buf = vec![0 as libc::c_char; 4096];
    loop {
        // SAFETY: an all-zero `group` is a valid value of this plain C struct; getgrnam_r fills it
        let mut gr: libc::group = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::group = std::ptr::null_mut();
        // SAFETY: `c` is NUL-terminated and outlives the call; `gr`, `buf` (with its true length) and `found` are
        // ours and live across it. The reentrant call writes only into them (getgrnam's static buffer is shared by
        // every thread and could be overwritten while it is read).
        let r = unsafe {
            libc::getgrnam_r(c.as_ptr(), &mut gr, buf.as_mut_ptr(), buf.len(), &mut found)
        };
        if r == libc::ERANGE && buf.len() < 1 << 20 {
            buf.resize(buf.len() * 4, 0);
            continue;
        }
        if r != 0 {
            eprintln!("group {}: {}", group, std::io::Error::from_raw_os_error(r));
            return None;
        }
        return (!found.is_null()).then_some(gr.gr_gid);
    }
}

/// `path` flushed to disk (before it is renamed into place: after a crash the new name never holds a file whose
/// data was not written yet)
pub fn sync_path(path: &str) -> std::io::Result<()> {
    std::fs::File::open(path)?.sync_all()
}

/// A config a service of its own reads (Hysteria runs as `hysteria`): owned by root, group of the service,
/// 0640 (no one else reads it). Without that group the file is left as it is.
pub fn service_readable(path: &str, group: &str) -> std::io::Result<()> {
    let Some(gid) = gid_of(group) else {
        return Ok(());
    };
    match std::os::unix::fs::chown(path, Some(0), Some(gid)) {
        Ok(()) => chmod_if_present(path, 0o640),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Sets `mode` on `path` when it exists (a missing file is fine: nothing to protect)
pub fn chmod_if_present(path: &str, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(m) if m.permissions().mode() & 0o7777 == mode => Ok(()),
        Ok(_) => std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Runs `prog` with `args` (never through a shell) and `env`, stdin closed, for at most `limit`: (exit status was 0,
/// stdout followed by stderr, trimmed). A program that does not finish in time is killed: Err. Its output is read
/// while it runs, so a chatty one never blocks on a full pipe.
pub fn run_cmd(
    prog: &str,
    args: &[&str],
    env: &[(&str, &str)],
    limit: std::time::Duration,
) -> Result<(bool, String), String> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = std::process::Command::new(prog)
        .args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: {}", prog, e))?;
    let pipe = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut r) = r {
                // at most 4 MiB is kept; a read error ends the output there
                if let Err(e) = r.by_ref().take(4 << 20).read_to_end(&mut buf) {
                    buf.extend_from_slice(format!("\n(output cut: {})", e).as_bytes());
                }
            }
            buf
        })
    };
    let out = pipe(
        child
            .stdout
            .take()
            .map(|o| Box::new(o) as Box<dyn Read + Send>),
    );
    let err = pipe(
        child
            .stderr
            .take()
            .map(|o| Box::new(o) as Box<dyn Read + Send>),
    );
    let end = std::time::Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Ok(s),
            Ok(None) if std::time::Instant::now() < end => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            Ok(None) => {
                if let Err(e) = child.kill() {
                    eprintln!("{}: could not be stopped: {}", prog, e);
                }
                if let Err(e) = child.wait() {
                    eprintln!("{}: {}", prog, e);
                }
                break Err(format!(
                    "{} did not finish within {} s",
                    prog,
                    limit.as_secs()
                ));
            }
            Err(e) => break Err(format!("{}: {}", prog, e)),
        }
    };
    let mut text = String::from_utf8_lossy(&out.join().unwrap_or_default()).to_string();
    text.push_str(&String::from_utf8_lossy(&err.join().unwrap_or_default()));
    status.map(|s| (s.success(), text.trim().to_string()))
}

/// A directory only its owner can enter (0700), made when missing
pub fn private_dir(path: &str) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    match std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
    {
        Ok(()) => chmod_if_present(path, 0o700),
        Err(e) => Err(e),
    }
}

/// The parts of a list written with commas or one a line
pub fn csv(s: &str) -> Vec<String> {
    s.split([',', '\n'])
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

pub fn load_env(path: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    // read as bytes: one line that is not valid UTF-8 (a name typed in another encoding) must not
    // make the whole file unreadable (the panel then came up on the default port behind Caddy)
    if let Ok(raw) = std::fs::read(path) {
        let t = String::from_utf8_lossy(&raw);
        for line in t.lines() {
            let l = line.trim();
            if l.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = l.split_once('=') {
                m.insert(k.trim().to_string(), v.trim().trim_matches('"').to_string());
            }
        }
    }
    m
}

/// The file this program runs from. When it was replaced while running (an update, or the other Kanki
/// service of the same machine updated the shared file), Linux names it "<path> (deleted)": the path
/// itself is what is meant.
pub fn exe_path() -> std::io::Result<std::path::PathBuf> {
    let p = std::env::current_exe()?;
    let s = p.to_string_lossy();
    Ok(match s.strip_suffix(" (deleted)") {
        Some(real) => std::path::PathBuf::from(real),
        None => p,
    })
}

/// Puts `bytes` in place of the program file `path` (mode 755). Written to a temporary file of this
/// process first and renamed over it: a crash never leaves half a program, and two updates of the same
/// file at once (the node and the agent of one server) never write into one temporary file. The new
/// program must start on this server (`version`) before it replaces the old one, so a broken download
/// or a build for another machine leaves the server running as it was. Nothing else is touched: the
/// settings (`/etc/kanki/*.env`, the saved tunnels) stay as they are.
pub fn swap_program(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    // the program that runs now stays next to it: without a way back nothing is replaced
    crate::selfup::keep_prev(path)?;
    swap_program_as(path, bytes, "kanki-panel")?;
    crate::selfup::swapped();
    Ok(())
}

/// Is this process root?
pub fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions and cannot fail
    unsafe { libc::geteuid() == 0 }
}

/// `swap_program` for a program whose `version` answers "`name` <version>" (kanki-tunnel's too)
pub fn swap_program_as(
    path: &std::path::Path,
    bytes: &[u8],
    name_word: &str,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "kanki-panel".into());
    clean_stale_updates(path, &name);
    let tmp = path.with_file_name(format!(".{}.{}.new", name, std::process::id()));
    let written = (|| {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o755)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.set_permissions(std::fs::Permissions::from_mode(0o755))?;
        f.sync_all()
    })();
    if let Err(e) = written {
        crate::sys::remove(&tmp);
        return Err(e.to_string());
    }
    if let Err(e) = check_program_as(&tmp, std::time::Duration::from_secs(20), name_word) {
        crate::sys::remove(&tmp);
        return Err(format!(
            "the new program does not start on this server, kept the old one: {}",
            e
        ));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        crate::sys::remove(&tmp);
        e.to_string()
    })
}

/// Runs `<path> version` and expects "`name_word` <version>" (kanki-panel, kanki-tunnel) within `limit`
pub fn check_program_as(
    path: &std::path::Path,
    limit: std::time::Duration,
    name_word: &str,
) -> Result<(), String> {
    use std::io::Read;
    // a file written just now can be "busy" for a moment: a fork of another thread made while it was open for
    // writing holds a copy of that descriptor until its exec closes it
    let mut tries = 0;
    let mut child = loop {
        let r = std::process::Command::new(path)
            .arg("version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn();
        match r {
            Ok(c) => break c,
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && tries < 20 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let end = std::time::Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if std::time::Instant::now() < end => {
                std::thread::sleep(std::time::Duration::from_millis(50))
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("it did not answer in time".into());
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let mut out = String::new();
    if let Some(mut o) = child.stdout.take() {
        let _ = o.read_to_string(&mut out);
    }
    if status.success()
        && out
            .trim_start()
            .strip_prefix(name_word)
            .is_some_and(|r| r.starts_with(' '))
    {
        Ok(())
    } else {
        Err(format!(
            "it answered {:?}",
            out.trim().chars().take(80).collect::<String>()
        ))
    }
}

/// Temporary files of updates that were cut off (a crash, a full disk) are removed; one younger than
/// ten minutes may belong to an update running right now (the other service of this machine) and stays
fn clean_stale_updates(path: &std::path::Path, name: &str) {
    let Some(dir) = path.parent() else { return };
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let prefix = format!(".{}.", name);
    for e in rd.flatten() {
        let f = e.file_name().to_string_lossy().to_string();
        if !f.starts_with(&prefix) || !f.ends_with(".new") {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map(|a| a.as_secs() > 600)
            .unwrap_or(false);
        if old {
            crate::sys::remove(&e.path());
        }
    }
}

/// After the program file was replaced: the other Kanki services of this machine that run the same
/// file (the node and the tunnel agent) restart onto the new one, so no old copy keeps running (and
/// keeps its disk space) and both parts of the server run one version. Only running ones restart.
pub fn restart_siblings() {
    let me = match std::env::args().nth(1).as_deref() {
        Some("node") => "kanki-node",
        Some("tunnel-agent") => "kanki-tunnel",
        _ => "kanki-panel",
    };
    let others: Vec<&str> = ["kanki-node", "kanki-tunnel"]
        .into_iter()
        .filter(|u| *u != me)
        .collect();
    let mut args = vec!["--no-block", "try-restart"];
    args.extend(others);
    let _ = std::process::Command::new("systemctl")
        .args(&args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// RFC 3986 percent-encoding (unreserved chars kept)
pub fn pct(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{:02X}", b));
        }
    }
    o
}

/// Undo percent-encoding ('+' stays '+'); bad escapes are kept as they are.
pub fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut o = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let h = |c: u8| (c as char).to_digit(16);
            if let (Some(x), Some(y)) = (h(b[i + 1]), h(b[i + 2])) {
                o.push((x * 16 + y) as u8);
                i += 3;
                continue;
            }
        }
        o.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&o).to_string()
}

pub fn b64(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::new();
    for ch in data.chunks(3) {
        let n = (ch[0] as u32) << 16
            | (*ch.get(1).unwrap_or(&0) as u32) << 8
            | *ch.get(2).unwrap_or(&0) as u32;
        o.push(T[(n >> 18 & 63) as usize] as char);
        o.push(T[(n >> 12 & 63) as usize] as char);
        o.push(if ch.len() > 1 {
            T[(n >> 6 & 63) as usize] as char
        } else {
            '='
        });
        o.push(if ch.len() > 2 {
            T[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    o
}

/// Standard base64 (padding optional, whitespace skipped); None on any other character
pub fn b64decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0;
    for ch in s.bytes() {
        let v = match ch {
            b'A'..=b'Z' => ch - b'A',
            b'a'..=b'z' => ch - b'a' + 26,
            b'0'..=b'9' => ch - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\r' | b'\n' | b'\t' => continue,
            _ => return None,
        } as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The TLS crypto provider every rustls config of the panel uses
pub fn tls_provider() -> std::sync::Arc<rustls::crypto::CryptoProvider> {
    std::sync::Arc::new(rustls::crypto::ring::default_provider())
}

/// SVG QR code (None if data too large)
pub fn qr_svg(data: &str) -> Option<String> {
    use qrcode::render::svg;
    // 3.68: nothing longer than a QR code can hold is even tried (no work for oversized input)
    if data.is_empty() || data.len() > 4096 {
        return None;
    }
    let code = qrcode::QrCode::new(data.as_bytes()).ok()?;
    Some(
        code.render::<svg::Color>()
            .min_dimensions(260, 260)
            .dark_color(svg::Color("#111111"))
            .light_color(svg::Color("#ffffff"))
            .build(),
    )
}

/// A user / config name: English letters and digits only, starting with a letter, 3 to 12 characters (like mahtab87).
/// WireGuard and AmneziaWG apps refuse tunnel names with other characters, so names stay this simple.
pub fn valid_cfg_name(s: &str) -> bool {
    let n = s.chars().count();
    (3..=12).contains(&n)
        && s.chars().all(|c| c.is_ascii_alphanumeric())
        && s.starts_with(|c: char| c.is_ascii_alphabetic())
}

/// A config name made from a Telegram name: only its English letters and digits are kept (emoji, stickers,
/// symbols, spaces and other alphabets are dropped), in lower case. None when less than 3 usable characters remain.
pub fn cfg_name_from(s: &str) -> Option<String> {
    let t: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_lowercase();
    let t: String = t
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .chars()
        .take(12)
        .collect();
    if valid_cfg_name(&t) {
        Some(t)
    } else {
        None
    }
}

/// The body of an answer, at most `max` bytes: refused by its stated length before anything is read, else
/// read chunk by chunk and dropped the moment it grows past `max` (a server that lies or sends no length
/// never fills the memory)
pub async fn body_capped(mut r: reqwest::Response, max: usize) -> Result<Vec<u8>, String> {
    if r.content_length().is_some_and(|n| n > max as u64) {
        return Err(format!("answer larger than {} bytes", max));
    }
    let mut buf = Vec::new();
    while let Some(c) = r.chunk().await.map_err(|e| e.to_string())? {
        if buf.len() + c.len() > max {
            return Err(format!("answer larger than {} bytes", max));
        }
        buf.extend_from_slice(&c);
    }
    Ok(buf)
}

#[cfg(test)]
mod body_tests {
    /// a local server answering `body`, once, with or without a length
    async fn serve(body: Vec<u8>, with_len: bool) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            // the whole request head is read before the answer goes out
            let mut req = Vec::new();
            let mut b = [0u8; 512];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut b).await.unwrap();
                assert!(n > 0, "the request ended early");
                req.extend_from_slice(&b[..n]);
            }
            let head = if with_len {
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                )
            } else {
                "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n".to_string()
            };
            s.write_all(head.as_bytes()).await.unwrap();
            s.write_all(&body).await.unwrap();
            s.shutdown().await.unwrap();
        });
        format!("http://{}/", addr)
    }

    #[tokio::test]
    async fn an_answer_past_the_cap_is_refused_with_or_without_a_length() {
        let http = reqwest::Client::new();
        for with_len in [true, false] {
            let u = serve(vec![b'a'; 100], with_len).await;
            assert_eq!(
                super::body_capped(http.get(&u).send().await.unwrap(), 100)
                    .await
                    .unwrap()
                    .len(),
                100
            );
            let u = serve(vec![b'a'; 101], with_len).await;
            assert!(
                super::body_capped(http.get(&u).send().await.unwrap(), 100)
                    .await
                    .is_err(),
                "length given: {}",
                with_len
            );
        }
    }
}

#[cfg(test)]
mod exe_tests {
    #[test]
    fn a_program_is_swapped_whole() {
        let d = std::env::temp_dir().join(format!("kanki-swap-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("kanki-panel");
        std::fs::write(&f, b"old").unwrap();
        // the new file must answer `version` before it is put in place
        let new = b"#!/bin/sh\necho kanki-panel 9.9.9\n";
        super::swap_program(&f, new).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), new);
        // the program before it stays next to it (the rollback), and nothing else
        assert_eq!(
            std::fs::read(d.join("kanki-panel.prev")).unwrap(),
            b"old".to_vec()
        );
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod name_tests {
    use super::*;

    #[test]
    fn config_names() {
        assert!(valid_cfg_name("mahtab87"));
        assert!(valid_cfg_name("Erfan456"));
        assert!(!valid_cfg_name("ab"));
        assert!(!valid_cfg_name("87mahtab"));
        assert!(!valid_cfg_name("mah_tab"));
        assert!(!valid_cfg_name("mahtab 87"));
        assert!(!valid_cfg_name("مهتاب"));
        assert!(!valid_cfg_name("abcdefghijklm"));
        assert_eq!(cfg_name_from("✨Mahtab 87🌙"), Some("mahtab87".into()));
        assert_eq!(cfg_name_from("𝓜𝓪𝓱𝓽𝓪𝓫"), None);
        assert_eq!(cfg_name_from("علی ali"), Some("ali".into()));
        assert_eq!(
            cfg_name_from("2024_erfan_dev_account"),
            Some("erfandevacco".into())
        );
        assert_eq!(cfg_name_from("محمد"), None);
    }
}

#[cfg(test)]
mod env_tests {
    #[test]
    fn a_bad_byte_in_one_line_keeps_the_others() {
        let p = std::env::temp_dir().join(format!("kanki-env-{}", super::rand_token(8)));
        std::fs::write(
            &p,
            b"PANEL_PORT=20973\nLOCAL_NAME=Ger\xe9many\nDOMAIN=a.b\n",
        )
        .unwrap();
        let m = super::load_env(p.to_str().unwrap());
        let _ = std::fs::remove_file(&p);
        assert_eq!(m.get("PANEL_PORT").map(|s| s.as_str()), Some("20973"));
        assert_eq!(m.get("DOMAIN").map(|s| s.as_str()), Some("a.b"));
    }
}

#[cfg(test)]
mod update_tests {
    use std::os::unix::fs::PermissionsExt;

    fn script(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{}\n", body)).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[test]
    fn only_a_program_that_starts_replaces_the_old_one() {
        let dir = std::env::temp_dir().join(format!("kanki-upd-{}", super::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let t = std::time::Duration::from_secs(5);
        assert!(super::check_program_as(
            &script(&dir, "good", "echo kanki-panel 9.9.9"),
            t,
            "kanki-panel"
        )
        .is_ok());
        assert!(super::check_program_as(
            &script(&dir, "bad", "echo Exec format error; exit 1"),
            t,
            "kanki-panel"
        )
        .is_err());
        assert!(super::check_program_as(
            &script(&dir, "slow", "sleep 5; echo kanki-panel 1"),
            std::time::Duration::from_millis(300),
            "kanki-panel"
        )
        .is_err());
        // another program's answer is not this one's
        assert!(super::check_program_as(
            &script(&dir, "kt", "echo kanki-tunnel 4.0.1"),
            t,
            "kanki-panel"
        )
        .is_err());
        assert!(super::check_program_as(
            &script(&dir, "kt2", "echo kanki-tunnel 4.0.1"),
            t,
            "kanki-tunnel"
        )
        .is_ok());
        assert!(super::check_program_as(
            &script(&dir, "kt3", "echo kanki-tunnelx 4.0.1"),
            t,
            "kanki-tunnel"
        )
        .is_err());
        // a download that is not a program at all: the old file stays as it was
        let prog = script(&dir, "kanki-panel", "echo kanki-panel 1.0.0");
        assert!(super::swap_program(&prog, b"not a program").is_err());
        assert_eq!(
            std::fs::read_to_string(&prog).unwrap(),
            "#!/bin/sh\necho kanki-panel 1.0.0\n"
        );
        // a good one takes its place, and no temporary file is left
        assert!(super::swap_program(&prog, b"#!/bin/sh\necho kanki-panel 2.0.0\n").is_ok());
        assert!(std::fs::read_to_string(&prog).unwrap().contains("2.0.0"));
        assert!(!std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".new")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod totp_tests {
    use super::*;

    #[test]
    fn totp_step_names_the_step_of_the_code() {
        let secret = totp_secret();
        let key = base32_decode(&secret);
        let at = 1_800_000_000;
        let step = (at / 30) as u64;
        assert_eq!(
            totp_step(&secret, &format!("{:06}", hotp(&key, step)), at),
            Some(step)
        );
        assert_eq!(
            totp_step(&secret, &format!("{:06}", hotp(&key, step - 1)), at),
            Some(step - 1)
        );
        assert_eq!(
            totp_step(&secret, &format!("{:06}", hotp(&key, step + 5)), at),
            None
        );
        assert_eq!(totp_step(&secret, "12345", at), None);
    }
}

#[cfg(test)]
mod private_tests {
    use super::*;

    /// 3.85: programs run without a shell (an argument is never read as shell code) and are killed at their limit
    #[test]
    fn commands_get_their_arguments_whole_and_stop_at_their_limit() {
        let w = "a'b; echo pwned $(id) `x`";
        let (ok, out) =
            run_cmd("printf", &["%s", w], &[], std::time::Duration::from_secs(5)).unwrap();
        assert!(ok);
        assert_eq!(out, w);
        let (ok, out) = run_cmd(
            "sh",
            &["-c", "printf %s \"$K\"; exit 3"],
            &[("K", "v1")],
            std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!((ok, out.as_str()), (false, "v1"));
        let t = std::time::Instant::now();
        let e = run_cmd("sleep", &["30"], &[], std::time::Duration::from_millis(300)).unwrap_err();
        assert!(e.contains("did not finish"), "{}", e);
        assert!(t.elapsed() < std::time::Duration::from_secs(5));
        assert!(run_cmd(
            "/nonexistent/program",
            &[],
            &[],
            std::time::Duration::from_secs(1)
        )
        .is_err());
        // a big output does not block the program on a full pipe
        let (ok, out) = run_cmd(
            "sh",
            &["-c", "head -c 300000 /dev/zero | tr '\\0' x"],
            &[],
            std::time::Duration::from_secs(10),
        )
        .unwrap();
        assert!(ok && out.len() == 300000);
    }

    #[test]
    fn passwords_of_every_era_open_and_old_ones_are_rewritten() {
        let new = hash_password("correct horse battery");
        assert!(
            new.starts_with("pbkdf2$600000$")
                && check_password(&new, "correct horse battery")
                && !check_password(&new, "wrong")
        );
        assert!(!needs_rehash(&new));
        // a 3.13 – 3.67 hash (120 000 rounds, RFC 8018 PBKDF2-HMAC-SHA256): still opens, is rewritten
        let mut out = [0u8; 32];
        ring::pbkdf2::derive(
            ring::pbkdf2::PBKDF2_HMAC_SHA256,
            std::num::NonZeroU32::new(120_000).unwrap(),
            b"saltsaltsaltsalt",
            b"old-pass",
            &mut out,
        );
        let old = format!("pbkdf2$120000$saltsaltsaltsalt${}", hex::encode(out));
        assert!(check_password(&old, "old-pass") && needs_rehash(&old));
        // the salted SHA-256 before that: opens once, then rewritten
        let legacy = format!("abc${}", sha256_hex("abcold-pass"));
        assert!(check_password(&legacy, "old-pass") && needs_rehash(&legacy));
        // a weakened stored hash (few rounds) never opens
        let mut weak = [0u8; 32];
        ring::pbkdf2::derive(
            ring::pbkdf2::PBKDF2_HMAC_SHA256,
            std::num::NonZeroU32::new(1).unwrap(),
            b"s",
            b"p",
            &mut weak,
        );
        assert!(!check_password(
            &format!("pbkdf2$1$s${}", hex::encode(weak)),
            "p"
        ));
    }

    #[test]
    fn log_lines_lose_their_secrets() {
        let wg = "aGVsbG8gd29ybGQgdGhpcyBpcyBhIHdpcmVndWFyZCE=";
        let l = format!(
            "sub kanki-12-4821930012345678901 GET /api/config/3/wg?sub=kanki-3-abcdef12&node=x bot 123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw key {} Authorization: Bearer abc.def hex 0123456789abcdef0123456789abcdef pass=hunter22 mine s3cretValue99",
            wg
        );
        let r = redact(&l, &["s3cretValue99".to_string()]);
        for leak in [
            "4821930012345678901",
            "abcdef12",
            "AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw",
            wg,
            "abc.def",
            "0123456789abcdef0123456789abcdef",
            "hunter22",
            "s3cretValue99",
        ] {
            assert!(!r.contains(leak), "{} in {}", leak, r);
        }
        assert!(
            r.contains("kanki-12-[secret]")
                && r.contains("node=x")
                && r.contains("123456789:[secret]"),
            "{}",
            r
        );
        // an ordinary line stays as it is
        let plain = "firewall: closed unused 51820/udp (no longer used by wg) at 2026-11-27 12:00";
        assert_eq!(redact(plain, &[]), plain);
    }

    #[test]
    fn only_public_addresses_pass_the_ssrf_guard() {
        for a in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.5.5",
            "192.168.0.1",
            "169.254.169.254",
            "100.64.1.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "224.0.0.1",
            "255.255.255.255",
        ] {
            assert!(!public_ip(a.parse().unwrap()), "{}", a);
        }
        for a in ["1.1.1.1", "8.8.8.8", "172.32.0.1", "2606:4700:4700::1111"] {
            assert!(public_ip(a.parse().unwrap()), "{}", a);
        }
        // NAT64 reaches the metadata address, IPv4-translated and site-local are not the internet
        for a in [
            "64:ff9b::a9fe:a9fe",
            "64:ff9b::808:808",
            "::ffff:0:7f00:1",
            "fec0::1",
            "feff::1",
        ] {
            assert!(!public_ip(a.parse().unwrap()), "{}", a);
        }
    }

    #[test]
    fn urls_in_log_lines_lose_codes_and_bot_tokens() {
        let l = "GET https://sub.example.com/sub/kanki-7-123456789012345678901234567890123456789/json 200; \
                 GET /sub/h/4821930012345678901 200; GET /sub/5550000000000/raw; \
                 POST https://api.telegram.org/bot123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw/sendMessage failed";
        let r = redact(l, &[]);
        for leak in [
            "123456789012345678901234567890123456789",
            "4821930012345678901",
            "5550000000000",
            "AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw",
        ] {
            assert!(!r.contains(leak), "{} in {}", leak, r);
        }
        assert!(
            r.contains("/sub/kanki-7-[secret]/json")
                && r.contains("/sub/h/[secret]")
                && r.contains("/bot123456789:[secret]/sendMessage"),
            "{}",
            r
        );
        // a path without secrets stays readable
        assert_eq!(
            redact("GET /api/users/12 200", &[]),
            "GET /api/users/12 200"
        );
    }

    #[test]
    fn the_client_is_the_last_hop_and_networks_never_widen() {
        let mut h = HeaderMap::new();
        h.append("x-forwarded-for", "6.6.6.6".parse().unwrap());
        h.append("x-forwarded-for", "1.2.3.4, 5.6.7.8".parse().unwrap());
        assert_eq!(
            client_ip(&h),
            "5.6.7.8",
            "the line the proxy added last counts"
        );
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", "::ffff:9.9.9.9".parse().unwrap());
        assert_eq!(client_ip(&h), "9.9.9.9");
        assert_eq!(client_ip(&HeaderMap::new()), "0.0.0.0");
        // a broken or too long prefix matches nothing (it used to become /32 or the whole family)
        for bad in [
            "10.0.0.0/x",
            "10.0.0.0/33",
            "::/129",
            "10.0.0.0/",
            "1.2.3.4/-1",
        ] {
            assert!(!in_cidr("10.0.0.5", bad) && !in_cidr("::1", bad), "{}", bad);
        }
        assert!(in_cidr("10.1.2.3", "10.0.0.0/8") && !in_cidr("11.0.0.1", "10.0.0.0/8"));
        // a mapped address is the IPv4 address it carries, both as the client and as the network
        assert!(in_cidr("::ffff:10.1.2.3", "10.0.0.0/8"));
        assert!(
            in_cidr("10.1.2.3", "::ffff:10.0.0.0/104")
                && !in_cidr("11.1.2.3", "::ffff:10.0.0.0/104")
        );
        assert!(!in_cidr("10.1.2.3", "::ffff:10.0.0.0/64"));
        assert!(
            in_cidr("2001:db8::1", "2001:db8::/32") && !in_cidr("2001:db9::1", "2001:db8::/32")
        );
        // the group lookup is thread safe and knows root
        let hs: Vec<_> = (0..8)
            .map(|_| std::thread::spawn(|| gid_of("root")))
            .collect();
        for h in hs {
            assert_eq!(h.join().unwrap(), Some(0));
        }
        assert_eq!(gid_of("no-such-group-kanki"), None);
    }

    #[tokio::test]
    async fn local_targets_are_refused_by_name_and_url() {
        assert!(public_host("localhost", 80, true).await.is_err());
        assert!(public_host("127.0.0.1", 8080, true).await.is_err());
        assert!(public_host("169.254.169.254", 80, true).await.is_err());
        assert!(public_host("10.0.0.5", 2096, false).await.is_err());
        assert!(public_host("10.0.0.5", 2096, true).await.is_ok());
        assert!(public_url("https://127.0.0.1:29332/api/users", false)
            .await
            .is_err());
        assert!(public_url("https://u:p@1.1.1.1/", false).await.is_err());
        assert!(public_url("file:///etc/passwd", false).await.is_err());
        assert!(public_url("https://1.1.1.1/", false).await.is_ok());
    }

    #[test]
    fn private_files_are_0600_and_replace_atomically() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("kanki-priv-{}", rand_token(8)));
        let d = dir.to_str().unwrap().to_string();
        private_dir(&d).unwrap();
        assert_eq!(
            std::fs::metadata(&d).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let f = format!("{}/users.json", d);
        write_private(&f, "one").unwrap();
        write_private(&f, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "two");
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // no temp file is left behind
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        chmod_if_present(&f, 0o600).unwrap();
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
        chmod_if_present(&format!("{}/missing", d), 0o600).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }
}

/// "host:port", with an IPv6 address in brackets ("[::1]:443")
pub fn host_port(host: &str, port: u16) -> String {
    let h = host.trim();
    if h.contains(':') && !h.starts_with('[') {
        format!("[{}]:{}", h, port)
    } else {
        format!("{}:{}", h, port)
    }
}

#[cfg(test)]
mod date_tests {
    use super::{civil, iso, stamp, unix_of};

    #[test]
    fn dates_match_the_calendar_both_ways() {
        assert_eq!(iso(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso(1_735_689_599), "2024-12-31T23:59:59Z");
        assert_eq!(stamp(1_799_150_400), "20270105-120000");
        assert_eq!(iso(0), "");
        // every day for ~550 years either side of 1970 comes back unchanged
        for day in -200_000i64..200_000 {
            let ts = day * 86_400 + 45_296;
            let (y, m, d, h, mi, se) = civil(ts);
            assert_eq!(unix_of(y, m, d, h, mi, se), Some(ts), "day {}", day);
        }
        assert_eq!(unix_of(2023, 2, 29, 0, 0, 0), None);
        assert_eq!(unix_of(1900, 2, 29, 0, 0, 0), None);
        assert_eq!(unix_of(2026, 13, 1, 0, 0, 0), None);
        assert_eq!(unix_of(2026, 4, 31, 0, 0, 0), None);
    }
}
