//! What the admin set: inbounds, outbounds, rules, servers and the settings around them, how they are kept, and each
//! user's own credentials.
use super::*;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Inbound {
    pub id: String,
    pub remark: String,
    pub enabled: bool,
    /// agent server id, or "local" (the panel server)
    pub server: String,
    /// vless | vmess | trojan | shadowsocks, or the admin's own: tunnel (everything goes to one place) | mixed (SOCKS5
    /// and HTTP with one account)
    pub protocol: String,
    pub port: u16,
    /// tcp | ws | grpc | httpupgrade | xhttp | kcp
    pub network: String,
    /// none | tls | reality
    pub security: String,
    /// ws / httpupgrade / xhttp path, tcp http-header path
    pub path: String,
    /// ws / httpupgrade / xhttp host, tcp http-header host
    pub host: String,
    /// grpc service name
    pub service: String,
    /// xhttp mode: auto | packet-up | stream-up | stream-one
    pub mode: String,
    /// tcp: "http" for the HTTP header camouflage, else none
    pub header: String,
    /// VLESS flow (xtls-rprx-vision on TCP + TLS / REALITY)
    pub flow: String,
    /// shadowsocks method and (2022) server key
    pub ss_method: String,
    pub ss_key: String,
    /// TLS: SNI, ALPN, certificate + key (PEM), client fingerprint
    pub sni: String,
    pub alpn: String,
    pub cert: String,
    pub key: String,
    pub fp: String,
    /// REALITY: target site, names, keys, short ids, spiderX
    pub dest: String,
    pub names: String,
    pub private: String,
    pub public: String,
    pub short_ids: String,
    pub spx: String,
    pub sniffing: bool,
    /// what the share link says (for a CDN in front): address, port, TLS at the CDN, SNI there
    pub link_host: String,
    pub link_port: u16,
    pub link_tls: bool,
    pub link_sni: String,
    /// users also get a copy of this inbound's link through its server's CDN domain (`XServer::cdn`)
    pub cdn: bool,
    /// the explicit CDN address users dial: a domain behind the CDN, or a clean IP of the CDN (then the
    /// CDN's domain comes from Host or the server's CDN domain). "" = the server's own address. When set,
    /// every link, subscription line and client config of this inbound goes through it, never straight
    /// to the server.
    pub cdn_address: String,
    /// 3.85: the port takes connections only from the CDN (the agent drops every other address), and only then
    /// does Xray take the user's address from the CDN's header. Needs `cdn_address` (no link goes straight to
    /// the server); a tunnel that forwards this port from another server stops working.
    pub cdn_only: bool,
    /// only these user ids (empty = every user with Xray)
    pub only: Vec<i64>,
    /// listen address ("" = every address)
    pub listen: String,
    /// the inbound stops when its traffic passes this (GB, 0 = no limit) or at this time (0 = never)
    pub total_gb: f64,
    pub expire: i64,
    /// sniffing: what to look at (empty = http, tls, quic), use it for the destination too (not only
    /// for routing), and only the connection metadata
    pub sniff_dest: Vec<String>,
    pub sniff_override: bool,
    pub sniff_meta: bool,
    /// accept the PROXY protocol (behind nginx / HAProxy)
    pub proxy_protocol: bool,
    /// TLS: lowest version, refuse unknown SNI, or a certificate from files on the server
    pub tls_min: String,
    pub reject_sni: bool,
    pub cert_file: String,
    pub key_file: String,
    /// REALITY: PROXY protocol version to the target, largest clock difference (ms)
    pub xver: u8,
    pub max_time_diff: u64,
    /// REALITY (4.0): the oldest Xray a client may run ("1.8.0"; "" = any)
    pub min_client: String,
    /// 4.0: the listening socket: TCP Fast Open, Multipath TCP, and how long sent data may stay unanswered before the
    /// connection is given up (ms, 0 = the system's own)
    pub tfo: bool,
    pub mptcp: bool,
    pub user_timeout: u32,
    /// WebSocket heartbeat (seconds)
    pub heartbeat: u32,
    /// gRPC: multi mode and authority (in the link)
    pub multi_mode: bool,
    pub authority: String,
    /// XHTTP padding, like 100-1000
    pub x_padding: String,
    /// mKCP tuning
    pub kcp_mtu: u32,
    pub kcp_tti: u32,
    pub kcp_up: u32,
    pub kcp_down: u32,
    pub kcp_cong: bool,
    /// VLESS / Trojan over TCP: where other traffic goes
    pub fallbacks: Vec<Fallback>,
    /// TLS: the certificate of the SNI domain from certbot on the server (Let's Encrypt, renewed by itself)
    pub acme: bool,
    /// TLS only: the client splits its TLS ClientHello (3.65), so a filter that reads the SNI from the
    /// first packet does not see it whole. Links carry `fragment=<FRAGMENT>`, and the full client configs
    /// send the proxy through a freedom outbound that fragments.
    pub fragment: bool,
    /// 4.1: VLESS' own encryption (ML-KEM-768 + X25519 between the user's app and this server): "" = off, or how it
    /// looks on the wire: "native", "xorpub" or "random". Without TLS it is what keeps a CDN or a relay in the middle
    /// from reading; only apps with a recent Xray (26 and later, Kanki's too) can use its links
    pub vless_enc: String,
    pub enc_private: String,
    pub enc_public: String,
    /// 4.3: the rest of what Xray can do (`InMore`)
    pub more: InMore,
}

/// REALITY hands every connection that is not one of our users' on to the target site: that is its disguise, and
/// nothing of it is counted for any user. A visitor (or a filter that looks) gets the site's page at full speed; what
/// keeps pulling data after `after` bytes is slowed down to `rate` bytes a second, so the server is worth nothing as
/// somebody's free relay (4.0; before, a target on a shared CDN carried strangers' whole traffic).
pub const FALLBACK_AFTER: u64 = 1 << 20;
pub const FALLBACK_RATE: u64 = 32 << 10;
pub const FALLBACK_BURST: u64 = 128 << 10;

/// The client-side fragment the links of a `fragment` inbound carry: packets, length, interval (ms)
pub const FRAGMENT: (&str, &str, &str) = ("tlshello", "100-200", "10-20");

/// `fragment=packets,length,interval` of a link, when it has one in a form Xray takes
pub(super) fn link_fragment(link: &str) -> Option<(String, String, String)> {
    let q = link.split('#').next()?.split_once('?')?.1;
    let v = q.split('&').find_map(|kv| kv.strip_prefix("fragment="))?;
    let v = v.replace("%2C", ",").replace("%2c", ",");
    let mut it = v.split(',');
    let (p, l, i) = (
        it.next()?.to_string(),
        it.next()?.to_string(),
        it.next()?.to_string(),
    );
    let range = |x: &str| {
        let (a, b) = x.split_once('-').unwrap_or((x, x));
        !a.is_empty()
            && !b.is_empty()
            && a.len() <= 5
            && b.len() <= 5
            && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit())
    };
    let packets_ok = p == "tlshello" || range(&p);
    (it.next().is_none() && packets_ok && range(&l) && range(&i)).then_some((p, l, i))
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Fallback {
    pub name: String,
    pub alpn: String,
    pub path: String,
    /// port, addr:port or a unix socket path
    pub dest: String,
    pub xver: u8,
}

/// A routing rule built in the panel: what matches, and the outbound it goes to.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct XRule {
    pub name: String,
    pub off: bool,
    /// lists separated by commas or new lines (geosite:, domain:, regexp:, geoip:, CIDR ...)
    pub domain: String,
    pub ip: String,
    pub port: String,
    /// tcp | udp | tcp,udp | ""
    pub network: String,
    /// http, tls, bittorrent, quic
    pub protocol: String,
    /// 4.3: where the user comes from: networks and ports
    pub source: String,
    pub source_port: String,
    /// inbound ids
    pub inbound: Vec<String>,
    /// panel user ids
    pub users: Vec<i64>,
    /// outbound tag (direct, block or one of ours), or a balancer's
    pub outbound: String,
}

/// An outbound built in the panel.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct XOut {
    pub tag: String,
    /// freedom | blackhole | socks | http | link | dns | wireguard | warp | json
    pub kind: String,
    pub address: String,
    pub port: u16,
    pub user: String,
    pub pass: String,
    /// kind "link": a vless:// vmess:// trojan:// ss:// link of another server
    pub link: String,
    /// kind "json": the whole outbound
    pub json: String,
    /// 4.3: the rest of what Xray can do with it
    pub more: OutMore,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct XServer {
    /// agent server id, or "local"
    pub server: String,
    /// the address users connect to (domain or IP); empty = the address the server reports from
    pub address: String,
    /// `address` is a domain: the server gets its certificate with certbot, and the server's TLS
    /// inbounds with the automatic certificate use it
    pub ssl: bool,
    /// a domain of this server behind a CDN (Cloudflare …), apart from `address`: the inbounds that can
    /// go through a CDN and have `cdn` on give users one more link with it. The main domain stays as it
    /// is, so REALITY and TCP links never go through the CDN.
    pub cdn: String,
}

/// Ports a CDN (Cloudflare) passes on to the server: with TLS, and without.
pub(super) const CDN_TLS_PORTS: &[u16] = &[443, 2053, 2083, 2087, 2096, 8443];
pub(super) const CDN_PLAIN_PORTS: &[u16] = &[80, 8080, 8880, 2052, 2082, 2086, 2095];

/// Why this inbound cannot go through a CDN ("" = it can). `cdn` is its server's CDN domain ("" = not
/// checked against it).
pub fn cdn_unfit(ib: &Inbound, cdn: &str) -> &'static str {
    if ib.protocol == "shadowsocks" {
        return "Shadowsocks cannot go through a CDN";
    }
    if ib.security == "reality" {
        return "REALITY cannot go through a CDN";
    }
    if !["ws", "httpupgrade", "xhttp", "grpc"].contains(&ib.network.as_str()) {
        return "only WS, HTTPUpgrade, XHTTP and gRPC go through a CDN";
    }
    let tls = ib.security == "tls";
    if tls && !CDN_TLS_PORTS.contains(&ib.port) {
        return "with TLS the CDN only passes ports 443, 2053, 2083, 2087, 2096 and 8443";
    }
    if !tls && !CDN_PLAIN_PORTS.contains(&ib.port) {
        return "without TLS the CDN only passes ports 80, 8080, 8880, 2052, 2082, 2086 and 2095";
    }
    let h = ib.host.trim();
    if ib.network != "grpc" && !h.is_empty() && (cdn.is_empty() || !h.eq_ignore_ascii_case(cdn)) {
        return "the Host of this inbound must be empty (the CDN sends its own domain)";
    }
    ""
}

/// The CDN domain of a server ("" = none).
pub fn server_cdn(s: &XraySettings, sid: &str) -> String {
    s.servers
        .iter()
        .find(|x| x.server == sid)
        .map(|x| x.cdn.trim().trim_matches('.').to_ascii_lowercase())
        .filter(|d| is_domain(d))
        .unwrap_or_default()
}

/// A domain (not an IP, not empty)?
pub(super) fn is_domain(d: &str) -> bool {
    let d = d.trim().trim_matches('.');
    d.parse::<std::net::IpAddr>().is_err()
        && d.contains('.')
        && d.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

/// The domain of a server whose certificate the panel keeps ("" = none).
pub fn server_domain(s: &XraySettings, sid: &str) -> String {
    s.servers
        .iter()
        .find(|x| x.server == sid && x.ssl && is_domain(&x.address))
        .map(|x| x.address.trim().trim_matches('.').to_ascii_lowercase())
        .unwrap_or_default()
}

/// The connection policy when the admin set none: handshake, connIdle, uplinkOnly, downlinkOnly (seconds). 4.0: Xray's
/// own values again. The tighter ones of 3.72 (120 / 1 / 1) ended a phone's quiet connections (messages, calls waiting)
/// every two minutes and cut a slow download one second after the app had finished asking; a revoked user needs none of
/// it, `krevoked` blocks them at once.
pub const POLICY_DEFAULT: (u32, u32, u32, u32) = (4, 300, 2, 5);

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct XraySettings {
    pub on: bool,
    /// Xray-core release tag ("" = latest)
    pub version: String,
    pub servers: Vec<XServer>,
    pub inbounds: Vec<Inbound>,
    pub block_private: bool,
    pub block_bt: bool,
    /// advanced: extra routing rules and outbounds (JSON arrays)
    pub rules: String,
    pub outbounds: String,
    pub secret: String,
    /// none | error | warning | info | debug ("" = warning)
    pub log_level: String,
    /// IPIfNonMatch | IPOnDemand ("" and the AsIs of before = IPIfNonMatch: see `server_strategy`)
    pub domain_strategy: String,
    /// Xray's own DNS servers (comma separated, empty = the system's)
    pub dns: String,
    /// resolve and connect over IPv4 only
    pub ipv4: bool,
    pub block_ads: bool,
    /// block Iranian sites and addresses (they must not see the server)
    pub block_ir: bool,
    pub rule_list: Vec<XRule>,
    pub outs: Vec<XOut>,
    /// the outbound everything else goes to ("" = direct)
    pub default_out: String,
    /// write Xray's access log (who opened what): off by default, it grows fast
    pub access_log: bool,
    /// connection policy in seconds (0 = Xray's own default): handshake, idle, after the uplink / downlink closed
    pub handshake: u32,
    pub conn_idle: u32,
    pub uplink_only: u32,
    pub downlink_only: u32,
    /// 4.3: outbounds that share the load, and how they are measured: the page that is opened ("" = `PROBE_URL`), every
    /// so many seconds (0 = 60)
    pub balancers: Vec<XBal>,
    pub probe_url: String,
    pub probe_every: u32,
    /// 4.3: DNS when a list of servers is not enough
    pub dns_more: XDns,
    /// 4.3: the lists of sites and countries: "" = the ones that come with Xray, or one of `GEO` (renewed every week)
    pub geo: String,
    /// 4.3: malware, phishing and miners (needs the Iranian lists)
    pub block_malware: bool,
    /// 4.3: other sections of Xray's config, laid over the finished one (`EXTRA_KEYS`)
    pub extra: serde_json::Map<String, Value>,
}

pub fn settings(app: &App) -> XraySettings {
    let s = load(app);
    if !s.secret.is_empty() {
        return s;
    }
    // the first read ever makes the secret, under the lock (two at once made two secrets, one lost)
    edit(app).1
}

/// The setting that keeps them
const SETTING: &str = "xray_cfg";

pub(super) fn load(app: &App) -> XraySettings {
    read(app).unwrap_or_else(|e| {
        eprintln!("xray: the settings are not read: {}", e);
        first_settings()
    })
}

/// What a panel that never had any starts with
fn first_settings() -> XraySettings {
    XraySettings {
        block_private: true,
        ..Default::default()
    }
}

/// `load` for a caller that must not take settings that cannot be read for «no Xray»
pub(crate) fn read(app: &App) -> Result<XraySettings, String> {
    let mut s: XraySettings = app.db.read_json(SETTING)?.unwrap_or_else(first_settings);
    // the CDN domain is the server's (4.0): kept with the server, read here; what stands in this setting is a copy
    if app.db.get(CDN_MOVED) == "1" {
        for x in s.servers.iter_mut() {
            x.cdn = crate::agents::cdn_of(app, &x.server);
        }
    }
    Ok(s)
}

/// The Xray settings are read, changed and written back by many requests: one at a time
pub(super) fn cfg_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

/// 3.85: the settings to change, with the lock held until the guard goes (two saves at once lost one of them).
/// Never call `edit` again, or anything that does, while holding it.
pub(super) fn edit(app: &App) -> (std::sync::MutexGuard<'static, ()>, XraySettings) {
    let g = cfg_lock();
    let mut s = load(app);
    if s.secret.is_empty() {
        s.secret = rand_token(40);
        save(app, &s);
    }
    (g, s)
}

/// Set once the CDN domains of the Xray servers were moved to the servers themselves
pub(super) const CDN_MOVED: &str = "mig_400_cdn";

/// Once (4.0): the CDN domain typed for an Xray server becomes the server's own
pub fn cdn_moves_once(app: &App) {
    if app.db.get(CDN_MOVED) == "1" {
        return;
    }
    for x in load(app)
        .servers
        .iter()
        .filter(|x| !x.cdn.trim().is_empty())
    {
        if crate::agents::cdn_of(app, &x.server).is_empty() {
            crate::agents::set_cdn(app, &x.server, x.cdn.trim());
        }
    }
    app.db.set(CDN_MOVED, "1");
}

pub(super) fn save(app: &App, s: &XraySettings) {
    app.db.save_json(SETTING, s);
}

/// A deleted user leaves the "only these users" lists of the inbounds. Its number goes to the next new
/// user, who must not get inbounds that were limited to the old one. A list that becomes empty would mean
/// "every user", so it keeps 0 (no user has that number): still nobody.
pub fn forget_user(app: &App, id: i64) {
    let (_cfg, mut s) = edit(app);
    let mut changed = false;
    for ib in s.inbounds.iter_mut().filter(|ib| ib.only.contains(&id)) {
        ib.only.retain(|x| *x != id);
        if ib.only.is_empty() {
            ib.only.push(0);
        }
        changed = true;
    }
    if changed {
        save(app, &s);
    }
}

// ------------------------------------------------------------------ per-user credentials

/// A stable UUID for a subscription code (changes when the user's link is renewed).
pub fn user_uuid(code: &str) -> String {
    let h = sha256_hex(&format!("kanki-xray|{}", code));
    let mut b: Vec<char> = h[..32].chars().collect();
    b[12] = '4';
    b[16] = ['8', '9', 'a', 'b'][(b[16].to_digit(16).unwrap_or(0) % 4) as usize];
    let s: String = b.into_iter().collect();
    format!(
        "{}-{}-{}-{}-{}",
        &s[..8],
        &s[8..12],
        &s[12..16],
        &s[16..20],
        &s[20..32]
    )
}

/// The Trojan / Shadowsocks password of an account from before 3.69 (`creds::xray_pass` picks)
pub(crate) fn user_pass(code: &str) -> String {
    sha256_hex(&format!("kanki-pass|{}", code))[..24].to_string()
}

pub(super) fn ss_key_len(method: &str) -> usize {
    if method == "2022-blake3-aes-128-gcm" {
        16
    } else {
        32
    }
}

pub(super) fn is_2022(method: &str) -> bool {
    method.starts_with("2022-")
}

pub(super) fn b64_std(b: &[u8]) -> String {
    crate::util::b64(b)
}

pub(super) fn b64_url(b: &[u8]) -> String {
    crate::util::b64(b)
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_string()
}

/// The Shadowsocks 2022 key bytes of an account from before 3.69 (`creds::ss_bytes` picks)
pub(crate) fn ss_legacy_bytes(code: &str) -> Vec<u8> {
    hex::decode(sha256_hex(&format!("kanki-ss|{}", code))).unwrap_or_default()
}

pub(super) fn ss_user_key(u: &User, method: &str) -> String {
    let h = crate::creds::ss_bytes(u);
    b64_std(&h[..ss_key_len(method).min(h.len())])
}

/// A REALITY key pair: (private, public), base64url without padding like `xray x25519`.
pub fn reality_keys() -> (String, String) {
    let mut k: [u8; 32] = rand::random();
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;
    let p = x25519_dalek::x25519(k, x25519_dalek::X25519_BASEPOINT_BYTES);
    (b64_url(&k), b64_url(&p))
}

pub(super) fn list(s: &str) -> Vec<String> {
    s.split(|c: char| c == ',' || c.is_whitespace())
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}
