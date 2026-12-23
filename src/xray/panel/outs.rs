//! Where traffic leaves a server: the outbounds the admin builds, one into another when wanted.
use super::*;

/// 4.3: what an outbound can do besides its everyday fields. Empty is as before.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct OutMore {
    /// freedom: how names are resolved (Xray's words; "" = as the settings say), and one address everything goes to
    pub strategy: String,
    pub redirect: String,
    /// the first packets go out in pieces: which ("tlshello" or "1-3"), how long, how far apart (ms)
    pub frag: String,
    pub frag_len: String,
    pub frag_wait: String,
    /// UDP starts with noise: one packet a line, "rand 10-20 10-16", "str hello 10", "hex 0a0b 5", "base64 aGk= 5"
    /// (kind, what, milliseconds after it)
    pub noise: String,
    /// blackhole: answers like a web server that forbids it, instead of silence
    pub reply: bool,
    /// dns: asks its server over tcp or udp ("" = as it came)
    pub net: String,
    /// wireguard (WARP, or any other): this side's key and addresses, the other side's key, address and extras
    pub wg_secret: String,
    pub wg_address: String,
    pub wg_peer: String,
    pub wg_psk: String,
    pub wg_endpoint: String,
    /// three numbers, "1,2,3", or their base64 (WARP's client id)
    pub wg_reserved: String,
    pub wg_mtu: u16,
    pub wg_keepalive: u16,
    /// proxies: how many connections share one (0 = each its own), the same for UDP, and what QUIC does there
    pub mux: i16,
    pub xudp: i16,
    pub xudp443: String,
    /// it goes out through another outbound (its tag), and from this address of the server
    pub via: String,
    pub from: String,
    /// WARP: the account of each Xray server (server id → account; the page gets the ids alone)
    #[serde(deserialize_with = "accounts")]
    pub warp: std::collections::BTreeMap<String, Warp>,
    /// the socket's other options by Xray's names, and anything else laid over the finished outbound
    pub sock: serde_json::Map<String, Value>,
    pub json: serde_json::Map<String, Value>,
}

/// The accounts as they are kept; the list of ids the page sends back holds none
fn accounts<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<std::collections::BTreeMap<String, Warp>, D::Error> {
    let v = Value::deserialize(d)?;
    if v.is_object() {
        serde_json::from_value(v).map_err(serde::de::Error::custom)
    } else {
        Ok(Default::default())
    }
}

/// The ways Xray resolves a name before it connects
pub(super) const STRATEGIES: [&str; 12] = [
    "",
    "AsIs",
    "UseIP",
    "UseIPv4",
    "UseIPv6",
    "UseIPv4v6",
    "UseIPv6v4",
    "ForceIP",
    "ForceIPv4",
    "ForceIPv6",
    "ForceIPv4v6",
    "ForceIPv6v4",
];

/// `5` or `5-10`
pub(super) fn span(t: &str) -> bool {
    let (a, b) = t.split_once('-').unwrap_or((t, t));
    match (a.trim().parse::<u32>(), b.trim().parse::<u32>()) {
        (Ok(a), Ok(b)) => a <= b && b <= 100_000,
        _ => false,
    }
}

/// `name:port`, `1.2.3.4:port` or `[v6]:port`
pub(super) fn host_and_port(t: &str) -> Option<(String, u16)> {
    let (h, p) = t.trim().rsplit_once(':')?;
    let h = h.trim_matches(['[', ']']);
    let port = p.parse().ok().filter(|p| *p > 0)?;
    let ok = is_domain(h) || h.parse::<std::net::IpAddr>().is_ok();
    ok.then(|| (h.to_string(), port))
}

/// WARP's three bytes: "1,2,3" or base64
fn reserved(t: &str) -> Option<Vec<u8>> {
    if t.contains(',') {
        let v: Option<Vec<u8>> = t.split(',').map(|x| x.trim().parse().ok()).collect();
        return v.filter(|v| v.len() == 3);
    }
    b64_any(t).filter(|v| v.len() == 3)
}

/// The noise as Xray's mask has it
fn noise(t: &str) -> Result<Vec<Value>, String> {
    let bad = |l: &str| format!("noise: «{}» is not like: rand 10-20 10-16", l);
    t.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            let [kind, what, delay] = w[..] else {
                return Err(bad(l));
            };
            if !span(delay) {
                return Err(bad(l));
            }
            match kind {
                "rand" if span(what) => Ok(json!({ "rand": what, "delay": delay })),
                "str" | "hex" | "base64" => {
                    Ok(json!({ "type": kind, "packet": what, "delay": delay }))
                }
                _ => Err(bad(l)),
            }
        })
        .collect()
}

impl OutMore {
    /// Checks what the admin wrote for an outbound of `kind`
    fn check(&self, tag: &str, kind: &str) -> Result<(), String> {
        let e = |why: &str| Err(format!("{}: {}", tag, why));
        if !STRATEGIES.contains(&self.strategy.as_str()) {
            return e("how names are resolved: AsIs, UseIP, UseIPv4 …");
        }
        if !self.redirect.is_empty() && host_and_port(&self.redirect).is_none() {
            return e("the address everything goes to looks like example.com:443");
        }
        if !self.frag.is_empty() {
            let packets =
                self.frag == "tlshello" || (span(&self.frag) && !self.frag.starts_with('0'));
            if !packets
                || !span(&self.frag_len)
                || self.frag_len.starts_with('0')
                || !span(&self.frag_wait)
            {
                return e("pieces: tlshello (or packets like 1-3), a length like 100-200, a wait like 10-20");
            }
        }
        if !["", "tcp", "udp"].contains(&self.net.as_str()) {
            return e("DNS over tcp or udp");
        }
        if !(-1..=1024).contains(&self.mux) || !(-1..=1024).contains(&self.xudp) {
            return e("shared connections: up to 1024 (0 = each its own)");
        }
        if !["", "reject", "allow", "skip"].contains(&self.xudp443.as_str()) {
            return e("QUIC in shared connections: reject, allow or skip");
        }
        if !self.from.is_empty() && self.from.parse::<std::net::IpAddr>().is_err() {
            return e("the address it leaves from is an IP of the server");
        }
        if ["tag", "protocol"]
            .iter()
            .any(|k| self.json.contains_key(*k))
        {
            return e("the extra JSON cannot change the tag or the protocol");
        }
        sock_known(&self.sock)?;
        if kind == "wireguard" {
            for (k, what) in [
                (&self.wg_secret, "this side's key"),
                (&self.wg_peer, "the other side's key"),
            ] {
                if !crate::wg::wg_key(k.trim()) {
                    return e(&format!("{} is 32 bytes in base64", what));
                }
            }
            if !self.wg_psk.is_empty() && !crate::wg::wg_key(self.wg_psk.trim()) {
                return e("the shared key is 32 bytes in base64");
            }
            if host_and_port(&self.wg_endpoint).is_none() {
                return e("the other side's address looks like engage.cloudflareclient.com:2408");
            }
            let net = |a: &str| {
                let (ip, n) = a.split_once('/').unwrap_or((a, "128"));
                ip.parse::<std::net::IpAddr>().is_ok() && n.parse::<u8>().is_ok_and(|n| n <= 128)
            };
            let l = csv(&self.wg_address);
            if l.is_empty() || !l.iter().all(|a| net(a)) {
                return e("this side's addresses look like 172.16.0.2/32");
            }
            if !self.wg_reserved.is_empty() && reserved(self.wg_reserved.trim()).is_none() {
                return e("the reserved bytes look like 1,2,3");
            }
            if self.wg_mtu != 0 && !(1280..=1500).contains(&self.wg_mtu) {
                return e("the MTU is 1280 to 1500");
            }
        }
        Ok(())
    }

    fn wireguard(&self) -> Value {
        let mut peer = json!({
            "publicKey": self.wg_peer.trim(),
            "endpoint": self.wg_endpoint.trim(),
            "allowedIPs": ["0.0.0.0/0", "::/0"],
        });
        if !self.wg_psk.is_empty() {
            peer["preSharedKey"] = json!(self.wg_psk.trim());
        }
        if self.wg_keepalive > 0 {
            peer["keepAlive"] = json!(self.wg_keepalive);
        }
        let mut s = json!({
            "secretKey": self.wg_secret.trim(),
            "address": csv(&self.wg_address),
            "peers": [peer],
            "mtu": if self.wg_mtu > 0 { self.wg_mtu } else { 1280 },
            // no interface of its own on the server
            "noKernelTun": true,
        });
        if let Some(r) = reserved(self.wg_reserved.trim()) {
            s["reserved"] = json!(r);
        }
        json!({ "protocol": "wireguard", "settings": s })
    }

    /// Lays the common options over a finished outbound
    fn over(&self, v: &mut Value) -> Result<(), String> {
        let mut masks = serde_json::Map::new();
        if !self.frag.is_empty() {
            masks.insert("tcp".into(), json!([{ "type": "fragment", "settings": { "packets": self.frag, "length": self.frag_len, "delay": self.frag_wait } }]));
        }
        let n = noise(&self.noise)?;
        if !n.is_empty() {
            masks.insert(
                "udp".into(),
                json!([{ "type": "noise", "settings": { "noise": n } }]),
            );
        }
        if !masks.is_empty() {
            lay_over(&mut v["streamSettings"]["finalmask"], &masks);
        }
        // (only VLESS and VMess share a connection)
        if ["vless", "vmess"].iter().any(|p| v["protocol"] == *p) && (self.mux > 0 || self.xudp > 0)
        {
            let mut m =
                json!({ "maxInnerConns": self.mux.max(0), "xudpMaxInnerConns": self.xudp.max(0) });
            if !self.xudp443.is_empty() {
                m["xudpProxyUDP443"] = json!(self.xudp443);
            }
            v["settings"]["multiplex"] = m;
        }
        if !self.via.is_empty() {
            v["streamSettings"]["sockopt"]["dialerProxy"] = json!(self.via);
        }
        if !self.from.is_empty() {
            v["sendThrough"] = json!(self.from);
        }
        if !self.sock.is_empty() {
            lay_over(&mut v["streamSettings"]["sockopt"], &self.sock);
        }
        if !self.json.is_empty() {
            lay_over(v, &self.json);
        }
        Ok(())
    }
}

/// The outbound of a panel-built outbound for server `sid`, or why it cannot be built. `ipv4` = names are resolved to
/// IPv4 only.
pub fn out_json(o: &XOut, ipv4: bool, sid: &str) -> Result<Value, String> {
    let tag = o.tag.trim();
    if o.kind == "warp" {
        let Some(w) = o.more.warp.get(sid) else {
            return Err(format!("{}: WARP has no account for this server yet", tag));
        };
        let own = XOut {
            kind: "wireguard".into(),
            more: w.over(&o.more),
            ..o.clone()
        };
        return out_json(&own, ipv4, sid);
    }
    let m = &o.more;
    m.check(tag, &o.kind)?;
    let mut v = match o.kind.as_str() {
        "blackhole" if m.reply => {
            json!({ "protocol": "blackhole", "settings": { "response": { "type": "http" } } })
        }
        "blackhole" => json!({ "protocol": "blackhole" }),
        "socks" | "http" => {
            if o.address.trim().is_empty() || o.port == 0 {
                return Err(format!("{}: address and port are required", tag));
            }
            let mut s = json!({ "address": o.address.trim(), "port": o.port });
            if !o.user.is_empty() {
                s["user"] = json!(o.user);
                s["pass"] = json!(o.pass);
            }
            json!({ "protocol": o.kind, "settings": s })
        }
        "link" => link_outbound(o.link.trim())?,
        "dns" => {
            let mut s = json!({});
            if !o.address.trim().is_empty() {
                s["rewriteAddress"] = json!(o.address.trim());
            }
            if o.port > 0 {
                s["rewritePort"] = json!(o.port);
            }
            if !m.net.is_empty() {
                s["rewriteNetwork"] = json!(m.net);
            }
            json!({ "protocol": "dns", "settings": s })
        }
        "wireguard" => m.wireguard(),
        "json" => match serde_json::from_str::<Value>(&o.json) {
            Ok(Value::Object(m)) => Value::Object(m),
            _ => return Err(format!("{}: the outbound is not a JSON object", tag)),
        },
        _ => {
            let mut s = json!({});
            if !m.strategy.is_empty() {
                s["domainStrategy"] = json!(m.strategy);
            } else if ipv4 {
                s["domainStrategy"] = json!("UseIPv4");
            }
            if !m.redirect.is_empty() {
                s["redirect"] = json!(m.redirect);
            }
            json!({ "protocol": "freedom", "settings": s })
        }
    };
    m.over(&mut v)?;
    flat(&mut v);
    v["tag"] = json!(tag);
    Ok(v)
}

/// Outbounds that go out through one another end at one that leaves the server, never in a circle; the tag they name is
/// there. An error names the outbound.
pub(super) fn check_chain(outs: &[XOut]) -> Result<(), String> {
    for o in outs {
        let (mut at, mut steps) = (o, 0);
        while !at.more.via.is_empty() {
            let Some(next) = outs.iter().find(|x| x.tag == at.more.via) else {
                return if at.more.via == "direct" {
                    Ok(())
                } else {
                    Err(format!(
                        "{}: there is no outbound «{}» to go through",
                        at.tag, at.more.via
                    ))
                };
            };
            at = next;
            steps += 1;
            if steps > outs.len() {
                return Err(format!("{}: it goes through itself in a circle", o.tag));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(kind: &str, more: OutMore) -> XOut {
        XOut {
            tag: "a".into(),
            kind: kind.into(),
            address: "1.2.3.4".into(),
            port: 1080,
            more,
            ..Default::default()
        }
    }

    #[test]
    fn an_outbound_without_extras_is_the_one_of_before() {
        let none = OutMore::default;
        assert_eq!(
            out_json(&out("freedom", none()), true, "").unwrap(),
            json!({ "protocol": "freedom", "settings": { "domainStrategy": "UseIPv4" }, "tag": "a" })
        );
        assert_eq!(
            out_json(&out("freedom", none()), false, "").unwrap(),
            json!({ "protocol": "freedom", "settings": {}, "tag": "a" })
        );
        assert_eq!(
            out_json(&out("socks", none()), false, "").unwrap(),
            json!({ "protocol": "socks", "settings": { "address": "1.2.3.4", "port": 1080 }, "tag": "a" })
        );
        assert_eq!(
            out_json(&out("blackhole", none()), false, "").unwrap(),
            json!({ "protocol": "blackhole", "tag": "a" })
        );
    }

    #[test]
    fn pieces_noise_sharing_and_chains() {
        let v = out_json(
            &out(
                "socks",
                OutMore {
                    frag: "tlshello".into(),
                    frag_len: "100-200".into(),
                    frag_wait: "10-20".into(),
                    noise: "rand 10-20 10-16\n\nhex 0a0b 5\n".into(),
                    mux: 8,
                    xudp443: "reject".into(),
                    via: "b".into(),
                    from: "9.9.9.9".into(),
                    sock: json!({ "tcpKeepAliveIdle": 60 })
                        .as_object()
                        .unwrap()
                        .clone(),
                    ..Default::default()
                },
            ),
            false,
            "",
        )
        .unwrap();
        assert_eq!(
            v["streamSettings"],
            json!({
                "finalmask": {
                    "tcp": [{ "type": "fragment", "settings": { "packets": "tlshello", "length": "100-200", "delay": "10-20" } }],
                    "udp": [{ "type": "noise", "settings": { "noise": [{ "rand": "10-20", "delay": "10-16" }, { "type": "hex", "packet": "0a0b", "delay": "5" }] } }],
                },
                "sockopt": { "dialerProxy": "b", "tcpKeepAliveIdle": 60 },
            })
        );
        // a SOCKS5 outbound shares no connection; one from a VLESS link does
        assert_eq!(
            (&v["sendThrough"], &v["settings"]["multiplex"]),
            (&json!("9.9.9.9"), &Value::Null)
        );
        let mut link = out(
            "link",
            OutMore {
                mux: 8,
                xudp443: "reject".into(),
                ..Default::default()
            },
        );
        link.link = "vless://11111111-2222-4333-8444-555555555555@1.2.3.4:443?type=tcp#x".into();
        assert_eq!(
            out_json(&link, false, "").unwrap()["settings"]["multiplex"],
            json!({ "maxInnerConns": 8, "xudpMaxInnerConns": 0, "xudpProxyUDP443": "reject" })
        );
        for bad in [
            OutMore {
                noise: "rand 10-20".into(),
                ..Default::default()
            },
            OutMore {
                noise: "xyz 1 2".into(),
                ..Default::default()
            },
            OutMore {
                frag: "tlshello".into(),
                ..Default::default()
            },
            OutMore {
                from: "eth0".into(),
                ..Default::default()
            },
            OutMore {
                strategy: "UseIPv5".into(),
                ..Default::default()
            },
            OutMore {
                redirect: "example.com".into(),
                ..Default::default()
            },
            OutMore {
                json: json!({ "tag": "x" }).as_object().unwrap().clone(),
                ..Default::default()
            },
        ] {
            assert!(
                out_json(&out("socks", bad.clone()), false, "").is_err(),
                "{:?}",
                bad
            );
        }
    }

    #[test]
    fn a_wireguard_way_out_is_checked_and_complete() {
        let k = |c: char| format!("{}=", c.to_string().repeat(43));
        let m = OutMore {
            wg_secret: k('A'),
            wg_peer: k('B'),
            wg_address: "172.16.0.2/32, 2606:4700::2/128".into(),
            wg_endpoint: "engage.cloudflareclient.com:2408".into(),
            wg_reserved: "1, 2,3".into(),
            ..Default::default()
        };
        let v = out_json(&out("wireguard", m.clone()), false, "").unwrap();
        assert_eq!(v["settings"]["reserved"], json!([1, 2, 3]));
        assert_eq!(v["settings"]["mtu"], 1280);
        assert_eq!(v["settings"]["noKernelTun"], true);
        assert_eq!(
            v["settings"]["peers"][0]["endpoint"],
            "engage.cloudflareclient.com:2408"
        );
        assert_eq!(reserved("AQID"), Some(vec![1, 2, 3]));
        for bad in [
            OutMore {
                wg_secret: "short".into(),
                ..m.clone()
            },
            OutMore {
                wg_address: "nowhere".into(),
                ..m.clone()
            },
            OutMore {
                wg_endpoint: "x:0".into(),
                ..m.clone()
            },
            OutMore {
                wg_reserved: "1,2".into(),
                ..m.clone()
            },
            OutMore {
                wg_mtu: 900,
                ..m.clone()
            },
        ] {
            assert!(out_json(&out("wireguard", bad), false, "").is_err());
        }
    }

    #[test]
    fn a_chain_leads_out_and_never_in_a_circle() {
        let o = |tag: &str, via: &str| XOut {
            tag: tag.into(),
            kind: "freedom".into(),
            more: OutMore {
                via: via.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(check_chain(&[o("a", "b"), o("b", "c"), o("c", "")]).is_ok());
        assert!(check_chain(&[o("a", "direct")]).is_ok());
        assert!(check_chain(&[o("a", "nobody")]).is_err());
        assert!(check_chain(&[o("a", "b"), o("b", "a")]).is_err());
        assert!(check_chain(&[o("a", "a")]).is_err());
    }
}
