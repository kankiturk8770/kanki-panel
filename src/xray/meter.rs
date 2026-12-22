//! What moved through the running Xray: each user's and inbound's bytes, who is online and from which addresses.
//!
//! 4.3: Xray's counters are read, never reset. They belong to one process of Xray, and so does the report's `run`: an agent
//! that restarts (every update does it) goes on in the same run and nothing it had read but not told yet is lost. The last
//! counters of the process before go along as `before`, so a restart of Xray loses nothing either.
use super::guard::cdn_edge;
use super::live::{user_id, warn_once};
use super::{grpc, inbound_ports, last_line, run, running_conf, BIN, QUICK, SERVICE};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The counters of one Xray process: user id → bytes, inbound tag → bytes
#[derive(Clone, Default, Debug, PartialEq)]
struct Reading {
    /// the process they belong to
    run: String,
    users: BTreeMap<i64, u64>,
    inbounds: BTreeMap<String, u64>,
}

impl Reading {
    /// As the panel reads it: { run, users: { "<id>": [bytes] }, inbounds: { "<tag>": bytes } }
    fn report(&self) -> Value {
        let users: Map<String, Value> = self
            .users
            .iter()
            .map(|(k, v)| (k.to_string(), json!([v])))
            .collect();
        json!({ "run": self.run, "users": users, "inbounds": self.inbounds })
    }
}

#[derive(Default)]
struct Meter {
    now: Reading,
    /// the last counters of the process before this one
    before: Option<Reading>,
    /// users whose bytes moved between the last two readings
    online: Vec<i64>,
}

impl Meter {
    fn take(&mut self, r: Reading) {
        // the first reading of this program says nothing of when the bytes moved
        let known = !self.now.run.is_empty();
        let same = self.now.run == r.run;
        let was = |id: &i64| {
            if same {
                self.now.users.get(id).copied()
            } else {
                None
            }
        };
        self.online = r
            .users
            .iter()
            .filter(|(id, b)| known && **b > was(id).unwrap_or(0))
            .map(|(id, _)| *id)
            .collect();
        if known && !same {
            self.before = Some(std::mem::take(&mut self.now));
        }
        self.now = r;
    }
}

fn meter() -> &'static Mutex<Meter> {
    static M: std::sync::OnceLock<Mutex<Meter>> = std::sync::OnceLock::new();
    M.get_or_init(Default::default)
}

/// The running Xray process by a name no other one has ("" = none runs)
fn process() -> String {
    crate::sys::service_run(SERVICE)
}

/// Xray's counters by user and by inbound
fn reading(run: String, counters: Vec<(String, u64)>) -> Reading {
    let mut r = Reading {
        run,
        ..Reading::default()
    };
    for (name, bytes) in counters {
        let e = match name.split(">>>").collect::<Vec<_>>().as_slice() {
            ["user", email, "traffic", _] => match user_id(email) {
                Some(id) => r.users.entry(id).or_default(),
                None => continue,
            },
            ["inbound", tag, "traffic", _] if *tag != "api" => {
                r.inbounds.entry(tag.to_string()).or_default()
            }
            _ => continue,
        };
        *e = e.saturating_add(bytes);
    }
    r
}

/// Reads Xray's counters. Blocking.
pub(super) fn collect() -> Result<(), String> {
    if !std::path::Path::new(BIN).exists() {
        return Ok(());
    }
    let name = process();
    if name.is_empty() {
        return Ok(());
    }
    let r = reading(name, grpc::counters()?);
    // restarted while it was read: whose counters these are is not known, the next round reads them again
    if process() != r.run {
        return Ok(());
    }
    meter().lock().unwrap_or_else(|e| e.into_inner()).take(r);
    Ok(())
}

/// The counters as the agent reports them: this process's, who is online, and the last ones of the process before
pub(super) fn report() -> Value {
    let m = meter().lock().unwrap_or_else(|e| e.into_inner());
    let mut v = m.now.report();
    v["online"] = json!(m.online);
    if let Some(b) = &m.before {
        v["before"] = b.report();
    }
    v
}

// ------------------------------------------------------------------ who is online, from where

/// Where each user's open connections come from: id → (address, seconds since it last did something)
pub(super) type Addresses = HashMap<i64, Vec<(String, i64)>>;

/// The addresses each user has open connections from now (connections from this server itself, such as a tunnel, are not
/// listed). None when this Xray cannot tell (an older one that still runs). Blocking; the answer is kept `ONLINE_FOR`.
pub(super) fn online() -> Option<Addresses> {
    const ONLINE_FOR: Duration = Duration::from_secs(10);
    static CACHE: Mutex<Option<(Instant, Option<Addresses>)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, v)) = cache.as_ref().filter(|c| c.0.elapsed() < ONLINE_FOR) {
        return v.clone();
    }
    let got = match grpc::online() {
        Ok(v) => Some(addresses(v, &answered(), crate::util::now())),
        Err(e) => {
            warn_once("who is connected cannot be read", &e);
            None
        }
    };
    *cache = Some((Instant::now(), got.clone()));
    got
}

/// The addresses of their own that one user has open connections from now
pub(super) fn addresses_of(id: i64) -> Vec<String> {
    match grpc::online() {
        Ok(v) => addresses(v, &HashMap::new(), 0)
            .remove(&id)
            .into_iter()
            .flatten()
            .map(|x| x.0)
            .collect(),
        Err(e) => {
            warn_once("who is connected cannot be read", &e);
            vec![]
        }
    }
}

/// `answered` = seconds since each address last answered on one of its connections. 3.85: a CDN edge is never a device
/// (many users share one, and one phone moves between them): such addresses are left out.
fn addresses(online: Vec<grpc::Online>, answered: &HashMap<String, i64>, now: i64) -> Addresses {
    let mut out = Addresses::new();
    for (email, ips) in online {
        let Some(id) = user_id(&email) else { continue };
        for (ip, opened) in ips {
            // (IPv6 comes as "[2001:db8::1]")
            let ip = ip.trim_matches(['[', ']']);
            if ip.parse::<std::net::IpAddr>().is_err() || cdn_edge(ip) {
                continue;
            }
            let idle = (now - opened).max(0);
            let idle = answered.get(ip).map_or(idle, |a| idle.min(*a));
            out.entry(id).or_default().push((ip.to_string(), idle));
        }
    }
    out
}

/// Seconds since the other end of the connections to Xray's TCP ports last answered, by address. A phone that changed its
/// network stays in Xray's own list until its old connections time out, minutes later: here it is quiet at once.
fn answered() -> HashMap<String, i64> {
    let ports: Vec<String> = inbound_ports(&running_conf())
        .into_iter()
        .filter(|(_, udp)| !udp)
        .map(|(p, _)| format!("sport = :{}", p))
        .collect();
    if ports.is_empty() {
        return HashMap::new();
    }
    let filter = format!("( {} )", ports.join(" or "));
    let (ok, out) = run("ss", &["-tnHOi", "state", "established", &filter], QUICK);
    if !ok {
        warn_once("the connections cannot be listed", last_line(&out));
        return HashMap::new();
    }
    quiet_for(&out)
}

/// `ss -tnHOi`: one line per connection: queues, this end, the other end, then its numbers (`lastack` in milliseconds, left
/// out when it is 0)
fn quiet_for(out: &str) -> HashMap<String, i64> {
    let mut m: HashMap<String, i64> = HashMap::new();
    for l in out.lines() {
        let mut w = l.split_whitespace();
        let Some((ip, _)) = w.nth(3).and_then(|x| x.rsplit_once(':')) else {
            continue;
        };
        let ip = ip.trim_matches(['[', ']']);
        let ip = ip.strip_prefix("::ffff:").unwrap_or(ip);
        let ms: i64 = w
            .find_map(|x| x.strip_prefix("lastack:")?.parse().ok())
            .unwrap_or(0);
        let e = m.entry(ip.to_string()).or_insert(i64::MAX);
        *e = (*e).min(ms / 1000);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(run: &str, u7: u64) -> Reading {
        let c = |n: &str, v: u64| (n.to_string(), v);
        reading(
            run.to_string(),
            vec![
                c("user>>>u7>>>traffic>>>uplink", u7),
                c("user>>>u7>>>traffic>>>downlink", 5),
                c("user>>>u8>>>traffic>>>uplink", 0),
                c("user>>>api>>>traffic>>>uplink", 3),
                c("inbound>>>in-a>>>traffic>>>uplink", 9),
                c("inbound>>>api>>>traffic>>>uplink", 9),
                c("outbound>>>direct>>>traffic>>>uplink", 9),
            ],
        )
    }

    #[test]
    fn the_counters_belong_to_one_process_of_xray() {
        let mut m = Meter::default();
        m.take(read("p1", 100));
        // what an agent that has just started reads says nothing of who is online now
        assert!(m.online.is_empty() && m.before.is_none());
        assert_eq!(m.now.users[&7], 105);
        assert_eq!(m.now.inbounds, BTreeMap::from([("in-a".to_string(), 9)]));
        m.take(read("p1", 100));
        assert!(m.online.is_empty());
        m.take(read("p1", 140));
        assert_eq!(m.online, vec![7]);
        // Xray restarted: its counters start again, the last ones of the old process go along
        m.take(read("p2", 3));
        assert_eq!(m.online, vec![7]);
        assert_eq!(m.before, Some(read("p1", 140)));
        assert_eq!((m.now.run.as_str(), m.now.users[&7]), ("p2", 8));
    }

    #[test]
    fn who_is_online_from_where_and_how_quiet() {
        let on = vec![
            (
                "u7".to_string(),
                [
                    ("1.2.3.4", 1000),
                    ("[2001:db8::1]", 940),
                    ("not-an-ip", 1000),
                    ("172.64.1.2", 1000),
                ]
                .map(|(a, t)| (a.to_string(), t))
                .to_vec(),
            ),
            ("x".to_string(), vec![("1.2.3.4".to_string(), 1000)]),
        ];
        // 1.2.3.4 opened its last connection 60 s ago and still answers on it (a long download)
        let ss = "0      0      [::ffff:9.9.9.9]:443 [::ffff:1.2.3.4]:55377 bbr wscale:9,9 lastsnd:4 lastack:2500 pacing_rate 3bps\n\
                  0      0      9.9.9.9:443 1.2.3.4:55400 cubic rto:201 lastsnd:4 lastrcv:9 lastack:900000\n\
                  0      0      [2001:db8::9]:443 [2001:db8::1]:55400 cubic rto:201 lastack:900000\n\
                  0      0      9.9.9.9:443 7.7.7.7:1 cubic rto:201\n";
        let quiet = quiet_for(ss);
        assert_eq!(quiet["1.2.3.4"], 2);
        assert_eq!((quiet["2001:db8::1"], quiet["7.7.7.7"]), (900, 0));
        let m = addresses(on, &quiet, 1060);
        assert_eq!(
            m,
            HashMap::from([(
                7,
                vec![("1.2.3.4".to_string(), 2), ("2001:db8::1".to_string(), 120)]
            )])
        );
    }
}
