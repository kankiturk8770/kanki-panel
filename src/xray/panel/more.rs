//! 4.3: the rest of what Xray can do with an inbound, kept apart from the everyday fields (`Inbound::more`). Empty is as
//! before: an inbound that uses none of it gives the same config and the same links to the byte.
use super::*;
use std::collections::BTreeMap;

/// Another address the inbound is reached at (a relay, a second name, a clean IP): one more link for every user
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct ExtAddr {
    /// added to the link's name
    pub name: String,
    pub host: String,
    /// 0 = the inbound's own
    pub port: u16,
    /// "" = as the inbound, "tls", or "none"
    pub tls: String,
    pub sni: String,
    pub fp: String,
    pub alpn: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct InMore {
    /// TLS: the newest version, cipher suites and curves (Xray's names; empty = its own choice)
    pub tls_max: String,
    pub ciphers: String,
    pub curves: String,
    /// TLS: Encrypted Client Hello: the name the world sees instead of the real one ("" = off), the server's keys and
    /// what the links say
    pub ech: String,
    pub ech_keys: String,
    pub ech_list: String,
    /// REALITY: the newest Xray a client may run, and its second signature (ML-DSA-65)
    pub max_client: String,
    pub mldsa: bool,
    pub mldsa_seed: String,
    pub mldsa_verify: String,
    /// REALITY: what a stranger gets of the target: MB at full speed, then KB a second (0 = `FALLBACK_AFTER` and `_RATE`)
    pub free_mb: u32,
    pub then_kb: u32,
    /// XHTTP's other settings, by Xray's names (what the client needs of them goes into the links)
    pub xhttp: serde_json::Map<String, Value>,
    /// WebSocket, HTTPUpgrade, XHTTP: headers of its own
    pub headers: BTreeMap<String, String>,
    /// how the packets look on the wire: Xray's `finalmask`
    pub mask: serde_json::Map<String, Value>,
    /// the socket's other options, by Xray's names
    pub sock: serde_json::Map<String, Value>,
    /// mKCP: window multiplier and the largest sending window
    pub kcp_cwnd: u32,
    pub kcp_window: u32,
    /// sniffing leaves these alone (comma separated)
    pub sniff_skip: String,
    pub sniff_skip_ip: String,
    pub ext: Vec<ExtAddr>,
    /// its traffic starts again from 0 every "day", "week" or "month" ("" = never), and the period it counts now
    pub reset: String,
    /// protocol "tunnel": where everything goes that comes in, and over what ("tcp", "udp", "tcp,udp")
    pub to: String,
    pub to_port: u16,
    pub nets: String,
    /// protocol "mixed" (SOCKS5 and HTTP): its one account
    pub user: String,
    pub pass: String,
    /// anything else of Xray's, laid over the finished inbound
    pub json: serde_json::Map<String, Value>,
}

/// The inbounds that carry the panel's users (the other two are the admin's own)
pub(super) const USER_PROTOCOLS: [&str; 4] = ["vless", "vmess", "trojan", "shadowsocks"];

/// XHTTP's settings Xray knows, without the ones with a field of their own
const XHTTP: &[&str] = &[
    "xPaddingObfsMode",
    "xPaddingKey",
    "xPaddingHeader",
    "xPaddingPlacement",
    "xPaddingMethod",
    "uplinkHTTPMethod",
    "sessionIDPlacement",
    "sessionIDKey",
    "sessionIDTable",
    "sessionIDLength",
    "seqPlacement",
    "seqKey",
    "uplinkDataPlacement",
    "uplinkDataKey",
    "uplinkChunkSize",
    "noGRPCHeader",
    "noSSEHeader",
    "scMaxEachPostBytes",
    "scMinPostsIntervalMs",
    "scMaxBufferedPosts",
    "scStreamUpServerSecs",
    "serverMaxHeaderBytes",
    "xmux",
    "h2Params",
];
/// … the ones only the server has any use for
const XHTTP_SERVER: &[&str] = &[
    "noSSEHeader",
    "scMaxBufferedPosts",
    "scStreamUpServerSecs",
    "serverMaxHeaderBytes",
];
/// The options of a socket Xray knows, without the ones with a field of their own
const SOCK: &[&str] = &[
    "mark",
    "tproxy",
    "domainStrategy",
    "dialerProxy",
    "tcpKeepAliveInterval",
    "tcpKeepAliveIdle",
    "tcpCongestion",
    "tcpWindowClamp",
    "tcpMaxSeg",
    "penetrate",
    "v6only",
    "interface",
    "customSockopt",
    "addressPortStrategy",
    "happyEyeballs",
];
/// The kinds of masks Xray has, for TCP and for UDP
const TCP_MASKS: &[&str] = &["fragment", "sudoku", "header-custom", "xmc", "filter"];
const UDP_MASKS: &[&str] = &[
    "salamander",
    "mkcp-legacy",
    "header-custom",
    "xdns",
    "xicmp",
    "noise",
    "sudoku",
    "realm",
    "udphop",
    "filter",
];
/// What the overlay may never touch: who the inbound is, where it listens, and its users
const NOT_HERE: &[&str] = &["tag", "port", "listen", "protocol"];

/// The options of a socket an outbound may set
pub(super) fn sock_known(m: &serde_json::Map<String, Value>) -> Result<(), String> {
    only_known(
        "socket",
        m,
        &[SOCK, &["tcpFastOpen", "tcpMptcp", "tcpUserTimeout"]].concat(),
    )
}

fn only_known(
    what: &str,
    m: &serde_json::Map<String, Value>,
    known: &[&str],
) -> Result<(), String> {
    match m.keys().find(|k| !known.contains(&k.as_str())) {
        Some(k) => Err(format!("{}: Xray has no «{}»", what, k)),
        None => Ok(()),
    }
}

/// `more` laid over `into`: objects are joined, everything else takes the place of what was there
pub(super) fn lay_over(into: &mut Value, more: &serde_json::Map<String, Value>) {
    if !into.is_object() {
        *into = json!({});
    }
    let Some(o) = into.as_object_mut() else {
        return;
    };
    for (k, v) in more {
        match v {
            Value::Object(m) => lay_over(o.entry(k.clone()).or_insert(json!({})), m),
            v => {
                o.insert(k.clone(), v.clone());
            }
        }
    }
}

/// A mask's list: every entry has a kind Xray knows
fn check_masks(m: &serde_json::Map<String, Value>) -> Result<(), String> {
    only_known("finalmask", m, &["tcp", "udp", "quicParams"])?;
    for (side, kinds) in [("tcp", TCP_MASKS), ("udp", UDP_MASKS)] {
        let Some(v) = m.get(side) else { continue };
        let Some(list) = v.as_array() else {
            return Err(format!("finalmask: {} is a list", side));
        };
        for x in list {
            let kind = x["type"].as_str().unwrap_or("");
            if !kinds.contains(&kind) {
                return Err(format!(
                    "finalmask: {} has {}, not «{}»",
                    side,
                    kinds.join(", "),
                    kind
                ));
            }
        }
    }
    Ok(())
}

/// A header an inbound may add: nothing that breaks the request, and not the one that has its own field
fn check_headers(h: &BTreeMap<String, String>) -> Result<(), String> {
    for (k, v) in h {
        let name_ok = !k.is_empty()
            && k.len() <= 64
            && k.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_');
        if !name_ok || v.len() > 1000 || v.chars().any(char::is_control) {
            return Err(format!("header «{}» cannot be sent", k));
        }
        if k.eq_ignore_ascii_case("host") {
            return Err("the Host header has a field of its own".into());
        }
    }
    Ok(())
}

impl ExtAddr {
    fn check(&mut self) -> Result<(), String> {
        self.host = self.host.trim().trim_matches(['[', ']', '.']).to_string();
        if !is_domain(&self.host) && self.host.parse::<std::net::IpAddr>().is_err() {
            return Err(format!(
                "another address: «{}» is no name and no IP",
                self.host
            ));
        }
        if !["", "tls", "none"].contains(&self.tls.as_str()) {
            return Err("another address: TLS as the inbound, on, or off".into());
        }
        if !self.sni.is_empty() && !is_domain(&self.sni) {
            return Err(format!("another address: «{}» is no name", self.sni));
        }
        self.name = self.name.trim().chars().take(30).collect();
        Ok(())
    }

    /// The inbound as a link through this address sees it
    pub(super) fn view(&self, ib: &Inbound) -> Inbound {
        let mut x = ib.clone();
        x.link_host = self.host.clone();
        x.link_port = self.port;
        x.cdn_address.clear();
        match self.tls.as_str() {
            "tls" => x.link_tls = true,
            "none" => {
                x.link_tls = false;
                x.security = "none".into();
            }
            _ => {}
        }
        if !self.sni.is_empty() {
            x.link_sni = self.sni.clone();
        }
        if !self.fp.is_empty() {
            x.fp = self.fp.clone();
        }
        if !self.alpn.is_empty() {
            x.alpn = self.alpn.clone();
        }
        let more = if self.name.is_empty() {
            self.host.as_str()
        } else {
            self.name.as_str()
        };
        x.remark = format!("{} · {}", ib.remark, more);
        x
    }
}

impl InMore {
    /// Checks what the admin wrote and drops what this kind of inbound has no use for
    pub(super) fn check(&mut self, ib: &Inbound) -> Result<(), String> {
        let tls = ib.security == "tls";
        let reality = ib.security == "reality";
        if !["", "1.0", "1.1", "1.2", "1.3"].contains(&self.tls_max.as_str()) {
            return Err("newest TLS version: 1.0, 1.1, 1.2 or 1.3".into());
        }
        if !self.tls_max.is_empty() && !ib.tls_min.is_empty() && self.tls_max < ib.tls_min {
            return Err("the newest TLS version is older than the oldest one".into());
        }
        let names = |t: &str, sep: char| {
            t.split(sep).all(|x| {
                let x = x.trim();
                !x.is_empty()
                    && x.len() <= 60
                    && x.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            })
        };
        if !self.ciphers.is_empty() && !names(&self.ciphers, ':') {
            return Err("cipher suites: Go's names with : between them, like TLS_AES_128_GCM_SHA256:TLS_AES_256_GCM_SHA384".into());
        }
        if !self.curves.is_empty() && !names(&self.curves, ',') {
            return Err(
                "curves: names with a comma between them, like X25519MLKEM768, X25519".into(),
            );
        }
        if !self.ech.is_empty() && !is_domain(&self.ech) {
            return Err(
                "Encrypted Client Hello: the name the world sees, like www.example.com".into(),
            );
        }
        if !tls {
            (self.ech, self.ech_keys, self.ech_list) = Default::default();
        }
        if !reality {
            self.mldsa = false;
            self.max_client.clear();
        }
        let ver = |v: &str| {
            let p: Vec<&str> = v.split('.').collect();
            p.len() <= 3 && p.iter().all(|x| x.parse::<u8>().is_ok())
        };
        if !self.max_client.is_empty() && !ver(&self.max_client) {
            return Err("the newest client version looks like 26.11.9 (empty = any)".into());
        }
        if self.free_mb > 1024 || self.then_kb > 1_000_000 {
            return Err("strangers: at most 1024 MB, then at most 1000000 KB a second".into());
        }
        only_known("XHTTP", &self.xhttp, XHTTP)?;
        only_known("socket", &self.sock, SOCK)?;
        check_masks(&self.mask)?;
        check_headers(&self.headers)?;
        if let Some(k) = NOT_HERE.iter().find(|k| self.json.contains_key(**k)) {
            return Err(format!("the extra JSON cannot change «{}»", k));
        }
        if self
            .json
            .get("settings")
            .is_some_and(|s| !s["clients"].is_null())
        {
            return Err("the extra JSON cannot change the users".into());
        }
        if !["", "day", "week", "month"].contains(&self.reset.as_str()) {
            return Err("traffic starts again every day, week or month, or never".into());
        }
        if self.ext.len() > 20 {
            return Err("at most 20 other addresses".into());
        }
        self.ext.iter_mut().try_for_each(ExtAddr::check)?;
        match ib.protocol.as_str() {
            "tunnel" => {
                self.to = self.to.trim().trim_matches(['[', ']']).to_string();
                if !is_domain(&self.to) && self.to.parse::<std::net::IpAddr>().is_err() {
                    return Err("tunnel: the name or IP everything goes to".into());
                }
                if self.to_port == 0 {
                    return Err("tunnel: the port everything goes to".into());
                }
                if self.nets.is_empty() {
                    self.nets = "tcp,udp".into();
                }
                if !["tcp", "udp", "tcp,udp"].contains(&self.nets.as_str()) {
                    return Err("tunnel: tcp, udp or both".into());
                }
            }
            // never a proxy anybody can use
            "mixed" => {
                for v in [&mut self.user, &mut self.pass] {
                    if v.is_empty() {
                        *v = rand_token(12);
                    }
                    if v.len() > 100 || v.chars().any(char::is_control) {
                        return Err("the account: up to 100 characters each".into());
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The keys only Xray itself can make, once, when they are asked for (`tool`)
    pub(super) fn keys(&mut self, old: Option<&InMore>) -> Result<(), String> {
        if self.ech.is_empty() {
            (self.ech_keys, self.ech_list) = Default::default();
        } else {
            match old.filter(|o| o.ech == self.ech && !o.ech_keys.is_empty()) {
                Some(o) => {
                    (self.ech_keys, self.ech_list) = (o.ech_keys.clone(), o.ech_list.clone())
                }
                None => (self.ech_keys, self.ech_list) = crate::xray::tool::ech(&self.ech)?,
            }
        }
        // the pair stays while the option is off: turning it on again gives the same links
        match old.filter(|o| !o.mldsa_seed.is_empty()) {
            Some(o) => {
                (self.mldsa_seed, self.mldsa_verify) =
                    (o.mldsa_seed.clone(), o.mldsa_verify.clone())
            }
            None => {
                (self.mldsa_seed, self.mldsa_verify) = if self.mldsa {
                    crate::xray::tool::mldsa()?
                } else {
                    Default::default()
                }
            }
        }
        Ok(())
    }
}

/// `streamSettings` with the rest of the options
pub(super) fn into_stream(ib: &Inbound, st: &mut Value) {
    let m = &ib.more;
    match ib.security.as_str() {
        "tls" => {
            let t = &mut st["tlsSettings"];
            if !m.tls_max.is_empty() {
                t["maxVersion"] = json!(m.tls_max);
            }
            if !m.ciphers.is_empty() {
                t["cipherSuites"] = json!(m.ciphers);
            }
            if !m.curves.is_empty() {
                t["curvePreferences"] = json!(list(&m.curves));
            }
            if !m.ech_keys.is_empty() {
                t["echServerKeys"] = json!(m.ech_keys);
            }
        }
        "reality" => {
            let r = &mut st["realitySettings"];
            if !m.max_client.is_empty() {
                r["maxClientVer"] = json!(m.max_client);
            }
            if m.mldsa && !m.mldsa_seed.is_empty() {
                r["mldsa65Seed"] = json!(m.mldsa_seed);
            }
            for k in ["limitFallbackUpload", "limitFallbackDownload"] {
                if m.free_mb > 0 {
                    r[k]["afterBytes"] = json!(u64::from(m.free_mb) << 20);
                }
                if m.then_kb > 0 {
                    let rate = u64::from(m.then_kb) << 10;
                    r[k]["bytesPerSec"] = json!(rate);
                    r[k]["burstBytesPerSec"] = json!(rate * 4);
                }
            }
        }
        _ => {}
    }
    match ib.network.as_str() {
        "xhttp" if !m.xhttp.is_empty() => lay_over(&mut st["xhttpSettings"], &m.xhttp),
        "kcp" => {
            if m.kcp_cwnd > 0 {
                st["kcpSettings"]["cwndMultiplier"] = json!(m.kcp_cwnd);
            }
            if m.kcp_window > 0 {
                st["kcpSettings"]["maxSendingWindow"] = json!(m.kcp_window);
            }
        }
        _ => {}
    }
    if !m.headers.is_empty() {
        let at = match ib.network.as_str() {
            "ws" => "wsSettings",
            "httpupgrade" => "httpupgradeSettings",
            "xhttp" => "xhttpSettings",
            _ => "",
        };
        if !at.is_empty() {
            st[at]["headers"] = json!(m.headers);
        }
    }
    if !m.mask.is_empty() {
        st["finalmask"] = json!(m.mask);
    }
    if !m.sock.is_empty() {
        lay_over(&mut st["sockopt"], &m.sock);
    }
}

/// The finished inbound with what goes around its transport
pub(super) fn into_inbound(ib: &Inbound, v: &mut Value) {
    let m = &ib.more;
    if v["sniffing"].is_object() {
        for (k, t) in [
            ("domainsExcluded", &m.sniff_skip),
            ("ipsExcluded", &m.sniff_skip_ip),
        ] {
            let l = csv(t);
            if !l.is_empty() {
                v["sniffing"][k] = json!(l);
            }
        }
    }
    if !m.json.is_empty() {
        lay_over(v, &m.json);
    }
}

/// `settings` of the two kinds of inbounds that carry no users of the panel
pub(super) fn own_settings(ib: &Inbound) -> Option<(&'static str, Value)> {
    let m = &ib.more;
    match ib.protocol.as_str() {
        "tunnel" => Some((
            "dokodemo-door",
            json!({ "address": m.to, "port": m.to_port, "network": m.nets }),
        )),
        "mixed" => Some((
            "mixed",
            json!({ "auth": "password", "accounts": [{ "user": m.user, "pass": m.pass }], "udp": true }),
        )),
        _ => None,
    }
}

/// What the client's side needs to know of these options: (name in a link, value). `sec` = the link's own security.
pub(super) fn into_link(ib: &Inbound, sec: &str) -> Vec<(&'static str, String)> {
    let m = &ib.more;
    let mut v = vec![];
    if ib.network == "xhttp" {
        let mut extra: serde_json::Map<String, Value> = m
            .xhttp
            .iter()
            .filter(|(k, _)| !XHTTP_SERVER.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        // a padding the server does not expect is refused (until 4.2 the links did not say it)
        let pad = ib.x_padding.trim();
        if !pad.is_empty() {
            extra.insert("xPaddingBytes".into(), json!(pad));
            v.push(("x_padding_bytes", pad.to_string()));
        }
        if !m.headers.is_empty() {
            extra.insert("headers".into(), json!(m.headers));
        }
        if !extra.is_empty() {
            v.push(("extra", Value::Object(extra).to_string()));
        }
    }
    if !m.mask.is_empty() {
        v.push(("fm", Value::Object(m.mask.clone()).to_string()));
    }
    if sec == "tls" && ib.security == "tls" && !m.ech_list.is_empty() {
        v.push(("ech", m.ech_list.clone()));
    }
    if sec == "reality" && m.mldsa && !m.mldsa_verify.is_empty() {
        v.push(("pqv", m.mldsa_verify.clone()));
    }
    v
}

/// Why today's apps refuse a link of this inbound ("" = they do not): Xray 26 dials VLESS and Trojan over the open
/// internet only with TLS, REALITY or VLESS' own encryption
pub(super) fn refused_by_apps(ib: &Inbound) -> &'static str {
    let open = ib.security != "tls" && ib.security != "reality" && !ib.link_tls;
    if open && ib.protocol == "vless" && ib.vless_enc.is_empty() {
        return "apps with a new Xray refuse VLESS without TLS, REALITY or its own encryption";
    }
    if open && ib.protocol == "trojan" {
        return "apps with a new Xray refuse Trojan without TLS";
    }
    ""
}

/// The period `now` is in, for traffic that starts again every day, week or month (by the panel's clock, UTC)
pub(super) fn period(every: &str, now: i64) -> i64 {
    let day = now.div_euclid(86_400);
    match every {
        "day" => day,
        // (day 0 was a Thursday)
        "week" => (day + 3).div_euclid(7),
        "month" => {
            // days since 0000-03-01, in eras of 400 years (the civil calendar)
            let z = day + 719_468;
            let era = z.div_euclid(146_097);
            let doe = z.rem_euclid(146_097);
            let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            (yoe + era * 400) * 12 + mp
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(v: Value) -> serde_json::Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn ib(protocol: &str, network: &str, security: &str) -> Inbound {
        Inbound {
            id: "a".into(),
            protocol: protocol.into(),
            network: network.into(),
            security: security.into(),
            remark: "DE".into(),
            port: 443,
            ..Default::default()
        }
    }

    #[test]
    fn an_overlay_joins_objects_and_replaces_the_rest() {
        let mut v = json!({ "a": { "x": 1, "y": [1, 2] }, "b": 2 });
        lay_over(
            &mut v,
            &map(json!({ "a": { "y": [3], "z": { "q": 1 } }, "c": null })),
        );
        assert_eq!(
            v,
            json!({ "a": { "x": 1, "y": [3], "z": { "q": 1 } }, "b": 2, "c": null })
        );
        let mut n = Value::Null;
        lay_over(&mut n, &map(json!({ "k": 1 })));
        assert_eq!(n, json!({ "k": 1 }));
    }

    #[test]
    fn a_typing_mistake_is_not_swallowed_by_xray_in_silence() {
        let good = InMore {
            xhttp: map(
                json!({ "scMaxEachPostBytes": "500000-1000000", "xmux": { "maxConcurrency": "16-32" } }),
            ),
            sock: map(json!({ "tcpKeepAliveIdle": 60, "tcpCongestion": "bbr" })),
            mask: map(
                json!({ "udp": [{ "type": "mkcp-legacy", "settings": { "header": "dns", "value": "www.example.com" } }] }),
            ),
            headers: BTreeMap::from([("X-A".to_string(), "b".to_string())]),
            ..Default::default()
        };
        let x = ib("vless", "xhttp", "tls");
        assert_eq!(good.clone().check(&x), Ok(()));
        for bad in [
            InMore {
                xhttp: map(json!({ "scMaxEachPostByte": 1 })),
                ..Default::default()
            },
            InMore {
                xhttp: map(json!({ "path": "/x" })),
                ..Default::default()
            },
            InMore {
                sock: map(json!({ "tcpKeepAlive": 1 })),
                ..Default::default()
            },
            InMore {
                mask: map(json!({ "udp": [{ "type": "dns" }] })),
                ..Default::default()
            },
            InMore {
                mask: map(json!({ "tcp": {} })),
                ..Default::default()
            },
            InMore {
                headers: BTreeMap::from([("Host".to_string(), "a".to_string())]),
                ..Default::default()
            },
            InMore {
                headers: BTreeMap::from([("A".to_string(), "a\r\nB: c".to_string())]),
                ..Default::default()
            },
            InMore {
                json: map(json!({ "port": 1 })),
                ..Default::default()
            },
            InMore {
                json: map(json!({ "settings": { "clients": [] } })),
                ..Default::default()
            },
            InMore {
                tls_max: "1.4".into(),
                ..Default::default()
            },
            InMore {
                ciphers: "A;B".into(),
                ..Default::default()
            },
            InMore {
                ech: "x".into(),
                ..Default::default()
            },
            InMore {
                reset: "year".into(),
                ..Default::default()
            },
            InMore {
                ext: vec![ExtAddr {
                    host: "a b".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
        ] {
            assert!(bad.clone().check(&x).is_err(), "{:?}", bad);
        }
        // a proxy is never open to everybody, and a tunnel leads somewhere
        let mut m = InMore::default();
        m.check(&ib("mixed", "tcp", "none")).unwrap();
        assert!(m.user.len() >= 8 && m.pass.len() >= 8);
        assert!(InMore::default()
            .check(&ib("tunnel", "tcp", "none"))
            .is_err());
    }

    #[test]
    fn nothing_set_is_nothing_written() {
        for (n, s) in [("tcp", "reality"), ("xhttp", "tls"), ("kcp", "none")] {
            let x = ib("vless", n, s);
            let was = json!({ "network": n, "tlsSettings": {}, "realitySettings": {} });
            let mut st = was.clone();
            into_stream(&x, &mut st);
            assert_eq!(st, was);
            let mut v = json!({ "tag": "in-a" });
            into_inbound(&x, &mut v);
            assert_eq!(v, json!({ "tag": "in-a" }));
            assert!(into_link(&x, s).is_empty());
        }
    }

    #[test]
    fn both_sides_hear_of_what_both_must_know() {
        let mut x = ib("vless", "xhttp", "tls");
        x.x_padding = "50-90".into();
        x.more = InMore {
            xhttp: map(json!({ "noSSEHeader": true, "scMaxEachPostBytes": 9 })),
            ech_keys: "SECRET".into(),
            ech_list: "LIST".into(),
            ..Default::default()
        };
        let mut st =
            json!({ "network": "xhttp", "xhttpSettings": { "path": "/p" }, "tlsSettings": {} });
        into_stream(&x, &mut st);
        assert_eq!(
            st["xhttpSettings"],
            json!({ "path": "/p", "noSSEHeader": true, "scMaxEachPostBytes": 9 })
        );
        assert_eq!(st["tlsSettings"]["echServerKeys"], "SECRET");
        let l = into_link(&x, "tls");
        let get = |k: &str| l.iter().find(|x| x.0 == k).map(|x| x.1.clone());
        assert_eq!(get("x_padding_bytes").as_deref(), Some("50-90"));
        let extra: Value = serde_json::from_str(&get("extra").unwrap()).unwrap();
        assert_eq!(
            extra,
            json!({ "scMaxEachPostBytes": 9, "xPaddingBytes": "50-90" })
        );
        assert_eq!(get("ech").as_deref(), Some("LIST"));
        assert!(!l.iter().any(|x| x.1.contains("SECRET")));
        // a TLS of the CDN in front has nothing to do with the server's
        x.security = "none".into();
        assert!(!into_link(&x, "tls").iter().any(|x| x.0 == "ech"));
        // REALITY's second signature: the seed stays on the server
        let mut r = ib("vless", "tcp", "reality");
        r.more = InMore {
            mldsa: true,
            mldsa_seed: "SEED".into(),
            mldsa_verify: "VERIFY".into(),
            free_mb: 2,
            then_kb: 10,
            ..Default::default()
        };
        assert_eq!(
            into_link(&r, "reality"),
            vec![("pqv", "VERIFY".to_string())]
        );
        let mut st = json!({ "realitySettings": {} });
        into_stream(&r, &mut st);
        assert_eq!(st["realitySettings"]["mldsa65Seed"], "SEED");
        assert_eq!(
            st["realitySettings"]["limitFallbackDownload"],
            json!({ "afterBytes": 2 << 20, "bytesPerSec": 10 << 10, "burstBytesPerSec": 40 << 10 })
        );
    }

    #[test]
    fn another_address_changes_only_the_way_there() {
        let mut x = ib("vless", "ws", "tls");
        x.sni = "de.example.com".into();
        x.cdn_address = "cdn.example.com".into();
        let e = ExtAddr {
            name: "Relay".into(),
            host: "ir.example.com".into(),
            port: 8443,
            sni: "front.example.com".into(),
            ..Default::default()
        };
        let v = e.view(&x);
        assert_eq!(
            (v.link_host.as_str(), v.link_port, v.link_sni.as_str()),
            ("ir.example.com", 8443, "front.example.com")
        );
        assert_eq!((v.remark.as_str(), v.path == x.path), ("DE · Relay", true));
        assert!(v.cdn_address.is_empty());
        let plain = ExtAddr {
            host: "1.2.3.4".into(),
            tls: "none".into(),
            ..Default::default()
        };
        assert_eq!(plain.view(&x).security, "none");
    }

    #[test]
    fn the_apps_refuse_what_xray_refuses() {
        assert!(!refused_by_apps(&ib("vless", "ws", "none")).is_empty());
        assert!(!refused_by_apps(&ib("trojan", "tcp", "none")).is_empty());
        let mut x = ib("vless", "kcp", "none");
        x.vless_enc = "random".into();
        assert!(refused_by_apps(&x).is_empty());
        let mut cdn = ib("vless", "ws", "none");
        cdn.link_tls = true;
        for ok in [
            cdn,
            ib("vless", "tcp", "reality"),
            ib("vmess", "ws", "none"),
            ib("shadowsocks", "tcp", "none"),
        ] {
            assert!(refused_by_apps(&ok).is_empty());
        }
    }

    #[test]
    fn a_period_ends_at_midnight_on_monday_and_on_the_first() {
        // 2026-12-22 (a Tuesday) 10:00 UTC
        let t = 1_797_933_600;
        let day = 86_400;
        assert_eq!(period("day", t), period("day", t + 13 * 3600));
        assert_ne!(period("day", t), period("day", t + 15 * 3600));
        // Monday 21 to Sunday 27
        assert_eq!(period("week", t - day), period("week", t + 5 * day));
        assert_ne!(period("week", t - 2 * day), period("week", t));
        assert_ne!(period("week", t + 6 * day), period("week", t));
        // December 1 to 31
        assert_eq!(period("month", t - 21 * day), period("month", t + 9 * day));
        assert_ne!(period("month", t - 22 * day), period("month", t));
        assert_ne!(period("month", t + 10 * day), period("month", t));
        // February of a leap year has a 29th (2028-02-29 and 2028-03-01)
        let leap = 1_835_395_200;
        assert_ne!(period("month", leap), period("month", leap + day));
        assert_eq!(period("month", leap), period("month", leap - 28 * day));
        assert_eq!(period("", t), 0);
    }
}
