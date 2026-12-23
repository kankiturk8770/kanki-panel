//! Addresses: who asks, what a network holds, what the panel is called from outside
use super::*;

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
pub(super) fn canonical(ip: IpAddr) -> IpAddr {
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

/// The TLS crypto provider every rustls config of the panel uses
pub fn tls_provider() -> std::sync::Arc<rustls::crypto::CryptoProvider> {
    std::sync::Arc::new(rustls::crypto::ring::default_provider())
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

/// "host:port", with an IPv6 address in brackets ("[::1]:443")
pub fn host_port(host: &str, port: u16) -> String {
    let h = host.trim();
    if h.contains(':') && !h.starts_with('[') {
        format!("[{}]:{}", h, port)
    } else {
        format!("{}:{}", h, port)
    }
}
