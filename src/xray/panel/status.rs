//! What the servers report: Xray's state, the traffic, who is connected and from where.
use super::*;

pub(super) fn last_status() -> &'static Mutex<HashMap<String, (i64, Value)>> {
    static S: OnceLock<Mutex<HashMap<String, (i64, Value)>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn ingest(app: &App, sid: &str, st: &Value) {
    if st.is_null() {
        last_status()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(sid);
        return;
    }
    last_status()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(sid.to_string(), (now(), st.clone()));
    note_traffic(sid, st, now());
    note_ips(sid, st, now());
    let counted = crate::xray::usage::count_report(app, &format!("xray_prev_{}", sid), st);
    count_inbounds(app, sid, st);
    periods(app, now());
    note_seen(app, sid, st, &counted, now());
}

/// `last_seen` of who is online on this server and had no traffic counted with this report (`count_report` has written
/// the others): in one transaction, none for an app's ping, and none again for `SEEN_EVERY`
fn note_seen(app: &App, sid: &str, st: &Value, counted: &HashSet<i64>, now: i64) {
    let busy = busy(sid, now);
    let on: Vec<i64> = st["online"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_i64())
        .filter(|id| busy.contains(id) && !counted.contains(id))
        .collect();
    if on.is_empty() {
        return;
    }
    let written = app.db.immediate(|c| {
        let e = |e: rusqlite::Error| e.to_string();
        let sql = "UPDATE users SET last_seen=?1 WHERE id=?2 AND last_seen<=?3";
        let mut s = c.prepare_cached(sql).map_err(e)?;
        for id in &on {
            s.execute([now, *id, now - SEEN_EVERY]).map_err(e)?;
        }
        Ok(())
    });
    if let Err(e) = written {
        eprintln!("xray: when the users of {} were last seen: {}", sid, e);
    }
}

/// How exact `last_seen` is for a user whose traffic is not counted
const SEEN_EVERY: i64 = 60;

/// Whose traffic on this server is more than an app's ping right now
fn busy(sid: &str, now: i64) -> HashSet<i64> {
    seen()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|((s, _), f)| s == sid && now - f.last < STRETCH_ENDS && f.real())
        .map(|((_, id), _)| *id)
        .collect()
}

/// This much in one stretch is more than an app's ping (a small request or two through every config of the server)
const XRAY_PING_BYTES: u64 = 16_384;
/// … and so is a little that comes again and again: in this many reports, over this many seconds
const AGAIN: u32 = 3;
const AGAIN_FOR: i64 = 25;
/// A stretch of traffic ends when nothing moved for this long
const STRETCH_ENDS: i64 = 60;

/// A user's traffic on a server
#[derive(Default)]
pub(super) struct Flow {
    /// Xray's counter, and the process it belongs to
    total: u64,
    run: String,
    /// when this stretch of traffic began, and when the counter last moved (0 = never)
    first: i64,
    last: i64,
    /// what moved in the stretch, and in how many reports
    stretch_bytes: u64,
    hits: u32,
}

impl Flow {
    /// More than what an app's ping leaves: somebody uses the server
    fn real(&self) -> bool {
        self.stretch_bytes >= XRAY_PING_BYTES
            || (self.hits >= AGAIN && self.last - self.first >= AGAIN_FOR)
    }
}

/// Per (server, user)
pub(super) type Traffic = HashMap<(String, i64), Flow>;

pub(super) fn seen() -> &'static Mutex<Traffic> {
    static S: OnceLock<Mutex<Traffic>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// A server's report: whose Xray traffic moved since the previous one
pub(super) fn note_traffic(sid: &str, st: &Value, now: i64) {
    let run = st["run"].as_str().unwrap_or("").to_string();
    let mut s = seen().lock().unwrap_or_else(|e| e.into_inner());
    for (id, v) in st["users"].as_object().into_iter().flatten() {
        let Ok(id) = id.parse::<i64>() else { continue };
        let total = v
            .as_array()
            .and_then(|a| a.first())
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        let e = s.entry((sid.to_string(), id)).or_insert_with(|| Flow {
            total,
            run: run.clone(),
            ..Default::default()
        });
        let moved = if e.run != run || total < e.total {
            total
        } else {
            total - e.total
        };
        if moved > 0 {
            if now - e.last >= STRETCH_ENDS {
                (e.first, e.stretch_bytes, e.hits) = (now, 0, 0);
            }
            e.last = now;
            e.stretch_bytes = e.stretch_bytes.saturating_add(moved);
            e.hits = e.hits.saturating_add(1);
        }
        e.total = total;
        e.run = run.clone();
    }
    // 3.85: users this server no longer reports (deleted, taken off) go once quiet for 10 minutes
    let reported: std::collections::HashSet<i64> = st["users"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(id, _)| id.parse().ok())
        .collect();
    s.retain(|(s2, id), e| s2 != sid || reported.contains(id) || now - e.last < 600);
}

/// How long a server's last report counts as current (3.85: reports come every 15 s plus the time a deploy takes;
/// 30 s made a server that was a little late drop out of the count)
pub(super) const STATUS_FRESH: i64 = 45;
/// How long an address Xray last listed still counts as a device (3.85: was 15 s, shorter than the time between
/// two reports, so devices kept falling out of the count between reports)
pub(super) const IP_FRESH: i64 = 35;

/// Used again this long after it was first listed: the address goes on, it did not only open a connection and leave it
const GOES_ON: i64 = 5;

/// An address a user has open connections from
#[derive(Clone, Copy)]
pub(super) struct Addr {
    /// when Xray first and last listed it
    first: i64,
    listed: i64,
    /// when its last connection was opened or answered (0 = the server is from before 4.3 and does not say)
    used: i64,
    /// it was more than an app's ping, whose idle connection stays listed until the whole batch is through; it is the same
    /// device for as long as it is listed
    real: bool,
}

/// Per (server, user, address)
pub(super) type IpSeen = HashMap<(String, i64, String), Addr>;

pub(super) fn ip_seen() -> &'static Mutex<IpSeen> {
    static S: OnceLock<Mutex<IpSeen>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// A server's report of the addresses each user has open connections from (newer Xray builds)
pub(super) fn note_ips(sid: &str, st: &Value, now: i64) {
    let Some(o) = st["online_ips"].as_object() else {
        return;
    };
    // whose traffic here is more than a ping's (`note_traffic` has had this report)
    let busy = busy(sid, now);
    let mut s = ip_seen().lock().unwrap_or_else(|e| e.into_inner());
    for (key, ips) in o {
        let Ok(id) = key.parse::<i64>() else { continue };
        let ips: Vec<&str> = ips
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str())
            .collect();
        // the only network listed is the one the traffic belongs to
        let alone = ips.windows(2).all(|w| ip_net(w[0]) == ip_net(w[1]));
        for ip in ips {
            let used = st["online_idle"][key][ip]
                .as_i64()
                .map_or(0, |idle| now - idle.max(0));
            let e = s
                .entry((sid.to_string(), id, ip.to_string()))
                .or_insert(Addr {
                    first: now,
                    listed: now,
                    used,
                    real: false,
                });
            // gone for longer than it counts: whoever comes from there now is new
            if now - e.listed >= IP_FRESH {
                (e.first, e.real) = (now, false);
            }
            e.listed = now;
            e.used = e.used.max(used);
            e.real |= busy.contains(&id) && (alone || e.used >= e.first + GOES_ON);
        }
    }
    s.retain(|_, e| now - e.listed < 600);
}

/// The devices of the Xray users, for the places of their accounts, and the servers ("x:<server>") that reported lately.
///
/// 3.77.3: a device is a network, not an address: a phone behind a carrier's NAT (Iran and Turkey mobile) opens its
/// connections from many addresses of one pool. An app's ping is one short connection: a device is listed in reports at
/// least 10 s apart. 3.77.4: a connection through the Iran tunnel comes from this server itself, which Xray does not
/// list: traffic that moves without a listed address is one device.
/// 4.3: a listed address is no proof that somebody is there (a phone that changed its network is listed for minutes):
/// what counts is when its connections were last used.
/// 4.6.4: nor is one that an app's ping left open (`Addr::real`), and two pings through the tunnel are no device either
/// (`Flow::real`).
pub fn devices(now: i64) -> (Vec<Seen>, std::collections::HashSet<String>) {
    // server → (its list tells the addresses, … and when each was last used)
    let fresh: HashMap<String, (bool, bool)> = last_status()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(_, (t, _))| now - t < STATUS_FRESH)
        .map(|(k, (_, v))| {
            let tells = (v["online_ips"].is_object(), v["online_idle"].is_object());
            (k.clone(), tells)
        })
        .collect();
    // where an account has a device without a place, its tries move the account's bytes: these say nothing of the others
    let held: std::collections::HashSet<(String, i64)> = {
        let p = crate::places::all();
        fresh
            .keys()
            .flat_map(|sid| {
                let drops = p.drops_on(&format!("x:{}", sid), "xray");
                drops.into_iter().map(|(id, _)| (sid.clone(), id))
            })
            .collect()
    };
    let mut nets: std::collections::BTreeMap<(i64, String, String), Seen> = Default::default();
    let mut listed: std::collections::HashSet<(String, i64)> = Default::default();
    for ((sid, id, ip), a) in ip_seen().lock().unwrap_or_else(|e| e.into_inner()).iter() {
        let Some((true, idle_known)) = fresh.get(sid) else {
            continue;
        };
        if now - a.listed >= IP_FRESH {
            continue;
        }
        listed.insert((sid.clone(), *id));
        if a.listed - a.first < 10 || (*idle_known && !a.real) {
            continue;
        }
        // a server from before 4.3 cannot tell a phone's old network from a second phone: one device
        let dev = if *idle_known {
            ip_net(ip)
        } else {
            String::new()
        };
        let used = if *idle_known { a.used } else { a.listed };
        let d = nets
            .entry((*id, sid.clone(), dev.clone()))
            .or_insert_with(|| Seen {
                user: *id,
                node: format!("x:{}", sid),
                proto: "xray".into(),
                dev,
                addrs: vec![],
                since: a.first,
                last: used,
            });
        d.addrs.push(ip.clone());
        d.since = d.since.min(a.first);
        d.last = d.last.max(used);
    }
    let mut s = seen().lock().unwrap_or_else(|e| e.into_inner());
    s.retain(|(sid, _), e| now - e.last < 600 || fresh.contains_key(sid));
    let mut alone: HashMap<(String, i64), usize> = HashMap::new();
    for (id, sid, _) in nets.keys() {
        *alone.entry((sid.clone(), *id)).or_default() += 1;
    }
    let mut out: Vec<Seen> = nets
        .into_iter()
        .map(|((id, sid, _), mut d)| {
            // the only network listed is the one its traffic belongs to (a long download over UDP or the CDN opens no
            // new connection)
            let at = (sid, id);
            if alone.get(&at) == Some(&1) && !held.contains(&at) {
                d.last = d.last.max(s.get(&at).map_or(0, |e| e.last));
            }
            d.addrs.sort();
            d
        })
        .collect();
    out.extend(
        s.iter()
            .filter(|(k, e)| {
                fresh.contains_key(&k.0)
                    && !listed.contains(*k)
                    && now - e.last < STRETCH_ENDS
                    && e.last - e.first >= 10
                    && e.real()
            })
            .map(|((sid, id), e)| Seen {
                user: *id,
                node: format!("x:{}", sid),
                proto: "xray".into(),
                dev: crate::places::UNLISTED.into(),
                since: e.first,
                last: e.last,
                ..Default::default()
            }),
    );
    (out, fresh.into_keys().map(|k| format!("x:{}", k)).collect())
}

/// The network of an address that counts as one device: IPv4 /16, IPv6 /48 (a carrier's NAT pool or a home's
/// prefix); private, loopback and carrier-grade NAT ranges (a tunnel arriving from inside) are one network.
pub fn ip_net(ip: &str) -> String {
    match ip
        .trim()
        .trim_start_matches('[')
        .split(']')
        .next()
        .unwrap_or("")
        .parse::<std::net::IpAddr>()
    {
        Ok(std::net::IpAddr::V4(a)) => {
            let o = a.octets();
            if a.is_private() || a.is_loopback() || (o[0] == 100 && (64..128).contains(&o[1])) {
                "local".into()
            } else {
                format!("{}.{}", o[0], o[1])
            }
        }
        Ok(std::net::IpAddr::V6(a)) => match a.to_ipv4_mapped() {
            Some(v4) => ip_net(&v4.to_string()),
            None => {
                let g = a.segments();
                format!("{:x}:{:x}:{:x}", g[0], g[1], g[2])
            }
        },
        Err(_) => ip.to_string(),
    }
}

/// The users whose Xray is closed on server `sid`: their devices are on other servers or protocols
pub fn closed_on(sid: &str) -> Vec<i64> {
    crate::places::all().closed_on(&format!("x:{}", sid), "xray")
}

/// The devices without a place on server `sid`: (user, address)
pub fn drops_on(sid: &str) -> Vec<(i64, String)> {
    crate::places::all().drops_on(&format!("x:{}", sid), "xray")
}

/// The panel server itself can run Xray too: deploy and count here every 15 seconds.
pub async fn local_loop(app: Arc<App>) {
    if let Err(e) = tokio::task::spawn_blocking(crate::xray::heal_guards).await {
        eprintln!("xray: the guards at startup: {}", e);
    }
    let mut last_err = String::new();
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
        // 3.85: a panel being moved leaves Xray as it is, like the sync loop (the new panel takes over from the backup)
        if crate::migrate::frozen() {
            continue;
        }
        let cfg = match cfg_for(&app, "local") {
            Ok(c) => c,
            Err(e) => {
                eprintln!("xray: this server's Xray is left as it is: {}", e);
                continue;
            }
        };
        if cfg.is_none() && !std::path::Path::new(crate::xray::UNIT).exists() {
            continue;
        }
        let force = take_repair("local") && cfg.is_some();
        let r = tokio::task::spawn_blocking(move || {
            let applied = crate::xray::applied_ver();
            let prep = if force {
                crate::xray::repair_prep()
            } else {
                Ok(())
            };
            let res = prep.and_then(|_| match &cfg {
                Some((c, v)) if force || *v != applied || !crate::xray::running() => {
                    crate::xray::deploy(Some((c, v)), None)
                }
                Some(_) => Ok(()),
                None => crate::xray::deploy(None, None),
            });
            (res, crate::xray::status())
        })
        .await;
        let (block, ips) = (closed_on("local"), drops_on("local"));
        if let Err(e) = tokio::task::spawn_blocking(move || {
            crate::xray::set_blocked(&block);
            crate::xray::set_ip_blocks(&ips);
        })
        .await
        {
            eprintln!("xray: the block task failed: {}", e);
        }
        if let Ok((res, mut st)) = r {
            match res {
                Err(e) => {
                    // the same error is logged once, not on every round
                    if e != last_err {
                        eprintln!("xray: {}", e);
                        last_err = e.clone();
                    }
                    // 3.85: a failed install has no status yet: the error is shown all the same
                    if !st.is_object() {
                        st = json!({});
                    }
                    st["deploy_error"] = json!(e);
                }
                Ok(()) => last_err.clear(),
            }
            ingest(&app, "local", &st);
        }
    }
}

// ------------------------------------------------------------------ repair (asked in the panel)

/// Server `sid` runs no Xray any more, or is gone: nothing it reported is kept
pub(crate) fn forget_reports(sid: &str) {
    last_status()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(sid);
    seen()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(s, _), _| s != sid);
    ip_seen()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(s, ..), _| s != sid);
    take_repair(sid);
}

pub(super) fn repairs() -> &'static Mutex<std::collections::HashSet<String>> {
    static S: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// Was a repair asked for this server? (asked once: reading it clears it)
pub fn take_repair(sid: &str) -> bool {
    repairs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(sid)
}

/// Seconds since the server last reported (None = never since the panel started)
pub(super) fn report_age(sid: &str) -> Option<i64> {
    last_status()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(sid)
        .map(|(at, _)| now() - *at)
}

pub(super) async fn repair_server(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    guard!(app, h, "nodes");
    let s = settings(&app);
    if !s.servers.iter().any(|x| x.server == id) {
        return err(StatusCode::NOT_FOUND, "this server is not an Xray server");
    }
    match cfg_for(&app, &id) {
        Ok(Some(_)) => {}
        Ok(None) => {
            return err(
                StatusCode::BAD_REQUEST,
                "nothing runs on this server: Xray is off, or the server has no inbound that is on",
            )
        }
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
    repairs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id.clone());
    let age = report_age(&id);
    Json(json!({ "ok": true, "waiting": age.map(|a| a > 60).unwrap_or(true), "age": age }))
        .into_response()
}
