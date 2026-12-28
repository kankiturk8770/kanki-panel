//! Which way traffic goes in a server's Xray: the rules, outbounds that share the load (balancers), names (DNS) and the
//! lists of sites and countries the rules speak of (geo files).
use super::*;

/// 4.3: outbounds that share the load, or stand in for each other: a rule sends to its tag as to any outbound's
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct XBal {
    pub tag: String,
    /// the outbounds in it (their tags)
    pub members: Vec<String>,
    /// "random" | "roundRobin" | "leastPing" (the quickest) | "leastLoad" (the steadiest)
    pub how: String,
    /// where everything goes while none of them answers ("" = as Xray does: the first)
    pub fallback: String,
}

/// 4.3: a DNS server of Xray's own
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct XDnsServer {
    /// 1.1.1.1, tcp://1.1.1.1, https://1.1.1.1/dns-query, quic+local://…, localhost, fakedns
    pub address: String,
    pub port: u16,
    /// only for these names (comma separated: domain:, geosite: …), and only answers in these networks count
    pub domains: String,
    pub expect: String,
    /// not asked for names no server is set for
    pub skip: bool,
    /// "" = as the others
    pub strategy: String,
    /// its questions leave through this outbound ("" = as the rules say)
    pub out: String,
}

/// 4.3: Xray's DNS when a list of servers is not enough
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct XDns {
    pub servers: Vec<XDnsServer>,
    /// one a line: a name and its address (or addresses, comma separated)
    pub hosts: String,
    /// UseIP | UseIPv4 | UseIPv6 ("" = as «IPv4 only» says)
    pub strategy: String,
    pub client_ip: String,
    pub no_cache: bool,
    /// an old answer is better than none while a new one is on its way
    pub stale: bool,
    pub parallel: bool,
    /// a name no rule names is asked of the matching servers alone
    pub no_fallback: bool,
}

/// The lists of sites and countries: "" = the ones that come with Xray
pub const GEO: &[(&str, &str, &str)] = &[
    (
        "iran",
        "https://github.com/Chocolate4U/Iran-v2ray-rules/releases/latest/download/geoip.dat",
        "https://github.com/Chocolate4U/Iran-v2ray-rules/releases/latest/download/geosite.dat",
    ),
    (
        "loyalsoldier",
        "https://github.com/Loyalsoldier/v2ray-rules-dat/releases/latest/download/geoip.dat",
        "https://github.com/Loyalsoldier/v2ray-rules-dat/releases/latest/download/geosite.dat",
    ),
];

/// Where the files of `geo` come from: (geoip.dat, geosite.dat)
pub fn geo_urls(geo: &str) -> Option<(&'static str, &'static str)> {
    GEO.iter().find(|g| g.0 == geo).map(|g| (g.1, g.2))
}

/// Which of our lists `url` is: its name in `GEO` and its file
pub(super) fn geo_file(url: &str) -> Option<(&'static str, &'static str)> {
    GEO.iter().find_map(|g| {
        let file = [(g.1, "geoip.dat"), (g.2, "geosite.dat")]
            .into_iter()
            .find(|x| x.0 == url)?;
        Some((g.0, file.1))
    })
}

/// The rule as a server with the inbounds `own` needs it: the inbounds of other servers are not named there, so deleting
/// one of those changes nothing on this server (its Xray is not started again). None = it is about others' alone
pub(super) fn rule_on(r: &XRule, own: &HashSet<&str>) -> Option<XRule> {
    let mut r = r.clone();
    let any = !r.inbound.is_empty();
    r.inbound.retain(|id| own.contains(id.as_str()));
    (!any || !r.inbound.is_empty()).then_some(r)
}

/// A rule of the panel's as Xray has it (None = it is off, matches nothing, or its outbound is not there).
/// `tags` = the outbounds, `balancers` = the balancers' tags.
pub(super) fn rule_json(r: &XRule, tags: &[String], balancers: &[String]) -> Option<Value> {
    let mut v = json!({ "type": "field" });
    let mut any = false;
    for (k, val) in [
        ("domain", csv(&r.domain)),
        ("ip", csv(&r.ip)),
        ("source", csv(&r.source)),
        ("protocol", csv(&r.protocol)),
    ] {
        if !val.is_empty() {
            v[k] = json!(val);
            any = true;
        }
    }
    for (k, val) in [
        ("port", &r.port),
        ("sourcePort", &r.source_port),
        ("network", &r.network),
    ] {
        let val = val.trim().replace(' ', "");
        if !val.is_empty() {
            v[k] = json!(val);
            any = true;
        }
    }
    if !r.inbound.is_empty() {
        v["inboundTag"] = json!(r
            .inbound
            .iter()
            .map(|i| format!("in-{}", i))
            .collect::<Vec<_>>());
        any = true;
    }
    if !r.users.is_empty() {
        v["user"] = json!(r
            .users
            .iter()
            .map(|i| format!("u{}", i))
            .collect::<Vec<_>>());
        any = true;
    }
    let out = if r.outbound.is_empty() {
        "direct".to_string()
    } else {
        r.outbound.clone()
    };
    if !any || r.off {
        return None;
    }
    if balancers.contains(&out) {
        v["balancerTag"] = json!(out);
    } else if tags.contains(&out) {
        v["outboundTag"] = json!(out);
    } else {
        return None;
    }
    Some(v)
}

/// The rules against known bad sites: only the Iranian lists have them
pub(super) fn malware_rules(s: &XraySettings) -> Vec<Value> {
    if !s.block_malware || s.geo != "iran" {
        return vec![];
    }
    vec![
        json!({ "type": "field", "domain": ["geosite:malware", "geosite:phishing", "geosite:cryptominers"], "outboundTag": "block" }),
        json!({ "type": "field", "ip": ["geoip:malware", "geoip:phishing"], "outboundTag": "block" }),
    ]
}

/// The balancers with at least one member that is there, and the watcher the two that measure need
pub(super) fn balancers_json(
    s: &XraySettings,
    tags: &[String],
) -> (Vec<Value>, Option<(&'static str, Value)>) {
    let mut out = vec![];
    let (mut ping, mut load): (Vec<String>, Vec<String>) = (vec![], vec![]);
    for b in &s.balancers {
        let members: Vec<&String> = b.members.iter().filter(|m| tags.contains(m)).collect();
        if members.is_empty() {
            continue;
        }
        let how = if b.how.is_empty() { "random" } else { &b.how };
        let mut v = json!({ "tag": b.tag, "selector": members, "strategy": { "type": how } });
        if tags.contains(&b.fallback) {
            v["fallbackTag"] = json!(b.fallback);
        }
        match how {
            "leastPing" => ping.extend(members.into_iter().cloned()),
            "leastLoad" => load.extend(members.into_iter().cloned()),
            _ => {}
        }
        out.push(v);
    }
    let url = if s.probe_url.trim().is_empty() {
        PROBE_URL
    } else {
        s.probe_url.trim()
    };
    let every = format!("{}s", if s.probe_every > 0 { s.probe_every } else { 60 });
    // Xray runs one watcher: the one that measures more serves both
    let watch = if !load.is_empty() {
        load.extend(ping);
        load.sort();
        load.dedup();
        Some((
            "burstObservatory",
            json!({ "subjectSelector": load, "pingConfig": { "destination": url, "interval": every, "sampling": 5, "timeout": "5s" } }),
        ))
    } else if !ping.is_empty() {
        Some((
            "observatory",
            json!({ "subjectSelector": ping, "probeURL": url, "probeInterval": every, "enableConcurrency": true }),
        ))
    } else {
        None
    };
    (out, watch)
}

/// What the watcher opens through every outbound
pub const PROBE_URL: &str = "https://www.gstatic.com/generate_204";

/// `dns` of the config, and the rules that send its questions their own way (None = the server's own DNS)
pub(super) fn dns_json(s: &XraySettings, tags: &[String]) -> (Option<Value>, Vec<Value>) {
    let d = &s.dns_more;
    let strategy = if !d.strategy.is_empty() {
        d.strategy.as_str()
    } else if s.ipv4 {
        "UseIPv4"
    } else {
        "UseIP"
    };
    let simple = csv(&s.dns);
    let mut rules = vec![];
    let servers: Vec<Value> = if d.servers.is_empty() {
        simple.iter().map(|x| json!(x)).collect()
    } else {
        d.servers
            .iter()
            .enumerate()
            .map(|(i, x)| {
                let mut v = json!({ "address": x.address.trim() });
                if x.port > 0 {
                    v["port"] = json!(x.port);
                }
                for (k, t) in [("domains", &x.domains), ("expectedIPs", &x.expect)] {
                    let l = csv(t);
                    if !l.is_empty() {
                        v[k] = json!(l);
                    }
                }
                if x.skip {
                    v["skipFallback"] = json!(true);
                }
                if !x.strategy.is_empty() {
                    v["queryStrategy"] = json!(x.strategy);
                }
                if tags.contains(&x.out) {
                    let tag = format!("dns-{}", i + 1);
                    v["tag"] = json!(tag);
                    rules.push(
                        json!({ "type": "field", "inboundTag": [tag], "outboundTag": x.out }),
                    );
                }
                v
            })
            .collect()
    };
    let hosts: serde_json::Map<String, Value> = hosts_of(&d.hosts)
        .into_iter()
        .map(|(k, v)| {
            let one = v.len() == 1;
            (k, if one { json!(v[0]) } else { json!(v) })
        })
        .collect();
    if servers.is_empty() && hosts.is_empty() {
        return (None, vec![]);
    }
    let mut v = json!({ "servers": servers, "queryStrategy": strategy });
    // names of its own and no servers: the server's own DNS answers the rest
    if servers_empty(&v) {
        v["servers"] = json!(["localhost"]);
    }
    if !hosts.is_empty() {
        v["hosts"] = Value::Object(hosts);
    }
    if !d.client_ip.is_empty() {
        v["clientIp"] = json!(d.client_ip);
    }
    for (k, on) in [
        ("disableCache", d.no_cache),
        ("serveStale", d.stale),
        ("enableParallelQuery", d.parallel),
        ("disableFallbackIfMatch", d.no_fallback),
    ] {
        if on {
            v[k] = json!(true);
        }
    }
    (Some(v), rules)
}

fn servers_empty(v: &Value) -> bool {
    v["servers"].as_array().is_none_or(|a| a.is_empty())
}

/// `name address[,address]` a line
fn hosts_of(t: &str) -> Vec<(String, Vec<String>)> {
    t.lines()
        .filter_map(|l| {
            let (name, to) = l.trim().split_once(char::is_whitespace)?;
            let to = csv(to);
            (!to.is_empty()).then(|| (name.to_string(), to))
        })
        .collect()
}

/// Checks the balancers: their names, their members, how they choose. `taken` = the outbounds' tags.
pub(super) fn check_balancers(l: &[XBal], outs: &[String], probe: &str) -> Result<(), String> {
    let mut seen: Vec<&str> = outs.iter().map(String::as_str).chain(["api"]).collect();
    for b in l {
        let t = b.tag.as_str();
        let name_ok = !t.is_empty()
            && t.len() <= 64
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !name_ok || t.starts_with("in-") || seen.iter().any(|x| x.eq_ignore_ascii_case(t)) {
            return Err(format!(
                "balancer «{}»: a name of its own in English letters, digits, - and _",
                t
            ));
        }
        seen.push(t);
        if b.members.is_empty() || b.members.iter().any(|m| !outs.contains(m)) {
            return Err(format!("balancer {}: pick its outbounds", t));
        }
        // Xray takes every outbound whose tag begins like a member's
        let other = outs.iter().find(|o| {
            !b.members.contains(o) && b.members.iter().any(|m| o.starts_with(m.as_str()))
        });
        if let Some(o) = other {
            return Err(format!(
                "balancer {}: {} would be in it too (its name begins like a member's): rename one",
                t, o
            ));
        }
        if !["", "random", "roundRobin", "leastPing", "leastLoad"].contains(&b.how.as_str()) {
            return Err(format!(
                "balancer {}: random, roundRobin, leastPing or leastLoad",
                t
            ));
        }
        if !b.fallback.is_empty() && !outs.contains(&b.fallback) {
            return Err(format!("balancer {}: its stand-in is an outbound", t));
        }
    }
    let p = probe.trim();
    if !p.is_empty()
        && (!(p.starts_with("https://") || p.starts_with("http://"))
            || p.len() > 300
            || p.chars().any(|c| c.is_whitespace() || c.is_control()))
    {
        return Err("the page that is opened to measure starts with https:// or http://".into());
    }
    Ok(())
}

/// Checks the DNS settings
pub(super) fn check_dns(d: &XDns, outs: &[String]) -> Result<(), String> {
    let strategies = ["", "UseIP", "UseIPv4", "UseIPv6", "UseSystem"];
    if d.servers.len() > 30 {
        return Err("DNS: at most 30 servers".into());
    }
    for x in &d.servers {
        let a = x.address.trim();
        let ok = a.parse::<std::net::IpAddr>().is_ok()
            || is_domain(a)
            || ["localhost", "fakedns"].contains(&a)
            || [
                "tcp://",
                "tcp+local://",
                "https://",
                "https+local://",
                "h2c://",
                "quic+local://",
            ]
            .iter()
            .any(|p| a.strip_prefix(p).is_some_and(|r| !r.is_empty()))
                && !a.chars().any(|c| c.is_whitespace() || c.is_control());
        if !ok {
            return Err(format!("DNS: «{}» is no DNS server", a));
        }
        if !strategies.contains(&x.strategy.as_str()) {
            return Err("DNS: UseIP, UseIPv4 or UseIPv6".into());
        }
        if !x.out.is_empty() && !outs.contains(&x.out) {
            return Err(format!("DNS: there is no outbound «{}»", x.out));
        }
    }
    if !strategies.contains(&d.strategy.as_str()) {
        return Err("DNS: UseIP, UseIPv4 or UseIPv6".into());
    }
    if !d.client_ip.is_empty() && d.client_ip.parse::<std::net::IpAddr>().is_err() {
        return Err("DNS: the address told to the servers is an IP".into());
    }
    let lines = d.hosts.lines().filter(|l| !l.trim().is_empty()).count();
    let read = hosts_of(&d.hosts);
    if read.len() != lines {
        return Err("DNS: a name of its own looks like: example.com 1.2.3.4".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server hears only of its own inbounds: deleting another server's changes nothing in its config
    #[test]
    fn a_rule_names_the_inbounds_of_the_server_it_goes_to() {
        let own = HashSet::from(["a"]);
        let r = |l: &[&str]| XRule {
            inbound: l.iter().map(|x| x.to_string()).collect(),
            domain: "example.com".into(),
            ..Default::default()
        };
        assert_eq!(rule_on(&r(&["a", "b"]), &own).unwrap().inbound, ["a"]);
        assert!(rule_on(&r(&["b"]), &own).is_none());
        assert!(rule_on(&r(&[]), &own).unwrap().inbound.is_empty());
    }

    fn tags(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn a_rule_goes_to_an_outbound_or_a_balancer() {
        let r = XRule {
            source: "10.0.0.0/8, 1.2.3.4".into(),
            source_port: "1000 - 2000".into(),
            port: "443".into(),
            outbound: "fast".into(),
            ..Default::default()
        };
        assert_eq!(
            rule_json(&r, &tags(&["direct"]), &tags(&["fast"])).unwrap(),
            json!({ "type": "field", "source": ["10.0.0.0/8", "1.2.3.4"], "port": "443", "sourcePort": "1000-2000", "balancerTag": "fast" })
        );
        assert_eq!(
            rule_json(&r, &tags(&["fast"]), &[]).unwrap()["outboundTag"],
            "fast"
        );
        assert!(rule_json(&r, &tags(&["direct"]), &[]).is_none());
        assert!(rule_json(&XRule::default(), &tags(&["direct"]), &[]).is_none());
    }

    #[test]
    fn balancers_bring_the_watcher_they_need() {
        let b = |tag: &str, how: &str, members: &[&str]| XBal {
            tag: tag.into(),
            how: how.into(),
            members: tags(members),
            fallback: "direct".into(),
        };
        let have = tags(&["direct", "a", "b"]);
        let mut s = XraySettings {
            balancers: vec![b("x", "", &["a", "gone"]), b("y", "random", &["gone"])],
            ..Default::default()
        };
        let (l, w) = balancers_json(&s, &have);
        assert_eq!(
            l,
            vec![
                json!({ "tag": "x", "selector": ["a"], "strategy": { "type": "random" }, "fallbackTag": "direct" })
            ]
        );
        assert!(w.is_none());
        s.balancers = vec![b("x", "leastPing", &["a", "b"])];
        s.probe_every = 30;
        let (_, w) = balancers_json(&s, &have);
        let (k, v) = w.unwrap();
        assert_eq!(
            (k, v["probeInterval"].as_str()),
            ("observatory", Some("30s"))
        );
        assert_eq!(v["subjectSelector"], json!(["a", "b"]));
        s.balancers.push(b("z", "leastLoad", &["b"]));
        let (k, v) = balancers_json(&s, &have).1.unwrap();
        assert_eq!(k, "burstObservatory");
        assert_eq!(v["subjectSelector"], json!(["a", "b"]));
        let outs = tags(&["a"]);
        assert!(check_balancers(&[b("x", "", &["a"])], &tags(&["a", "direct"]), "").is_ok());
        for bad in [
            b("a", "", &["a"]),
            b("in-x", "", &["a"]),
            b("x y", "", &["a"]),
            b("x", "best", &["a"]),
            b("x", "", &[]),
            b("x", "", &["b"]),
        ] {
            let bad = XBal {
                fallback: String::new(),
                ..bad
            };
            assert!(
                check_balancers(std::slice::from_ref(&bad), &outs, "").is_err(),
                "{:?}",
                bad
            );
        }
        assert!(check_balancers(&[], &outs, "ftp://x").is_err());
        // Xray would take de2 too
        let near = tags(&["direct", "de", "de2"]);
        assert!(check_balancers(&[b("x", "", &["de"])], &near, "").is_err());
        assert!(check_balancers(&[b("x", "", &["de", "de2"])], &near, "").is_ok());
    }

    #[test]
    fn dns_as_simple_as_before_or_whole() {
        let mut s = XraySettings::default();
        assert_eq!(dns_json(&s, &[]), (None, vec![]));
        s.dns = "1.1.1.1, https://8.8.8.8/dns-query".into();
        s.ipv4 = true;
        assert_eq!(
            dns_json(&s, &[]).0.unwrap(),
            json!({ "servers": ["1.1.1.1", "https://8.8.8.8/dns-query"], "queryStrategy": "UseIPv4" })
        );
        s.dns_more = XDns {
            servers: vec![
                XDnsServer {
                    address: "1.1.1.1".into(),
                    out: "warp".into(),
                    ..Default::default()
                },
                XDnsServer {
                    address: "78.157.42.100".into(),
                    port: 53,
                    domains: "domain:ir, geosite:category-ir".into(),
                    expect: "geoip:ir".into(),
                    skip: true,
                    ..Default::default()
                },
            ],
            hosts: "a.example.com 1.2.3.4\nb.example.com 1.1.1.1, 1.0.0.1\n".into(),
            strategy: "UseIP".into(),
            stale: true,
            ..Default::default()
        };
        assert!(check_dns(&s.dns_more, &tags(&["warp"])).is_ok());
        assert!(check_dns(&s.dns_more, &[]).is_err());
        let (d, rules) = dns_json(&s, &tags(&["warp"]));
        assert_eq!(
            d.unwrap(),
            json!({
                "servers": [
                    { "address": "1.1.1.1", "tag": "dns-1" },
                    { "address": "78.157.42.100", "port": 53, "domains": ["domain:ir", "geosite:category-ir"], "expectedIPs": ["geoip:ir"], "skipFallback": true },
                ],
                "queryStrategy": "UseIP",
                "hosts": { "a.example.com": "1.2.3.4", "b.example.com": ["1.1.1.1", "1.0.0.1"] },
                "serveStale": true,
            })
        );
        assert_eq!(
            rules,
            vec![json!({ "type": "field", "inboundTag": ["dns-1"], "outboundTag": "warp" })]
        );
        // names of its own alone: the server's DNS answers the rest
        let only = XraySettings {
            dns_more: XDns {
                hosts: "a.b 1.2.3.4".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            dns_json(&only, &[]).0.unwrap()["servers"],
            json!(["localhost"])
        );
        for bad in ["", "https://", "1.1.1.1 x", "ftp://1.1.1.1"] {
            let d = XDns {
                servers: vec![XDnsServer {
                    address: bad.into(),
                    ..Default::default()
                }],
                ..Default::default()
            };
            assert!(check_dns(&d, &[]).is_err(), "{:?}", bad);
        }
        let d = XDns {
            hosts: "example.com".into(),
            ..Default::default()
        };
        assert!(check_dns(&d, &[]).is_err());
    }

    #[test]
    fn bad_sites_are_blocked_only_with_lists_that_name_them() {
        let mut s = XraySettings {
            block_malware: true,
            ..Default::default()
        };
        assert!(malware_rules(&s).is_empty(), "Xray's own lists have none");
        s.geo = "iran".into();
        assert_eq!(malware_rules(&s).len(), 2);
        assert!(geo_urls("iran").is_some() && geo_urls("").is_none());
        for (name, ip, site) in GEO {
            assert_eq!(geo_file(ip), Some((*name, "geoip.dat")));
            assert_eq!(geo_file(site), Some((*name, "geosite.dat")));
        }
        assert_eq!(geo_file("https://example.com/geoip.dat"), None);
    }
}
