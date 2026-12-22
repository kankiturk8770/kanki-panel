//! The panel's side of its VPN servers: every round each of them gets its users and answers with what they moved. One round
//! at a time (`sync_lock`), so traffic is never counted twice.
use crate::apply::{local_info_async, SyncReq, SyncResp};
use crate::counted::Counted;
use crate::db::{Node, User};
use crate::nodecall::{node_call, node_legacy, remote_info, OFF_TIMEOUT, SYNC_TIMEOUT};
use crate::places::{self, Places, Round, Seen};
use crate::util::now;
use crate::wg::{PeerSpec, PeerStat};
use crate::App;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// What server `n` should have: its users on each of its cores, and what the places of their accounts allow there. With
/// it the keys it gets: (user, protocol, public key)
fn desired_for(
    app: &App,
    places: &Places,
    users: &[User],
    n: &Node,
) -> (SyncReq, Vec<(i64, String, String)>) {
    let info = crate::api::node_info(n);
    let has = |k: &str| info[k].as_str().map(|s| !s.is_empty()).unwrap_or(false);
    let off = crate::cores::off_list(app, &n.id);
    let is_off = |c: &str| off.iter().any(|x| x == c);
    let (wg_on, awg_on) = (
        has("wg_pub") && !is_off("wg"),
        has("awg_pub") && !is_off("awg"),
    );
    let mut req = SyncReq::default();
    let mut map = vec![];
    // drain: no new users here, on any core; the users assigned by name or there when it was drained stay
    let keep = app.db.drain_keep(n);
    let here: Vec<&User> = users
        .iter()
        .filter(|u| u.active() && app.db.serves(u, n, keep.as_ref()))
        .collect();
    let closed = |u: &User, p: &str| places.is_closed(u.id, &n.id, p);
    req.kcore = Some(serde_json::json!({}));
    req.block = ["wg", "awg"]
        .iter()
        .flat_map(|p| {
            let drops = places.drops_on(&n.id, p);
            drops
                .into_iter()
                .map(move |(_, at)| format!("{} {}", p, at))
        })
        .collect();
    req.off = off.clone();
    req.install = crate::servers::missing_cores(app, n, &info);
    req.mtu = crate::mtu::ifaces(app, n);
    req.hy2_conf = Some(crate::corecfg::hy2(app));
    let out: HashMap<i64, Vec<String>> =
        places
            .out_on(&n.id, "hy2")
            .into_iter()
            .fold(HashMap::new(), |mut m, (id, login)| {
                m.entry(id).or_insert_with(Vec::new).push(login);
                m
            });
    for u in here.iter().copied() {
        for (proto, on) in [("wg", wg_on), ("awg", awg_on)] {
            if !on || !u.has_proto(proto) || closed(u, proto) {
                continue;
            }
            if let Some(p) = app.db.ensure_peer(u.id, &n.id, proto) {
                let spec = PeerSpec {
                    pubkey: p.pubkey.clone(),
                    psk: p.psk.clone(),
                    ip: p.ip.clone(),
                };
                if proto == "wg" {
                    req.wg.push(spec)
                } else {
                    req.awg.push(spec)
                }
                map.push((u.id, proto.to_string(), p.pubkey));
            }
        }
        if !u.has_proto("hy2") || is_off("hy2") || closed(u, "hy2") {
            continue;
        }
        // the links carry the derived password; a link made before 3.51 carries the code, which the node only
        // gets as a one-way digest (3.85.2: the code itself never leaves the panel)
        req.hy2
            .insert(crate::creds::hy2_pass(u), u.username.clone());
        req.hy2
            .insert(crate::hy2::code_key(&u.code), u.username.clone());
        // how many devices may log in here: as many as come (0), unless the account has more of them than places
        let cap = places.places_on(u.id, &n.id, "hy2");
        req.limits.insert(u.username.clone(), (cap.unwrap_or(0), 0));
        if let Some(cap) = cap {
            req.hy2_cap.insert(u.username.clone(), cap);
            if let Some(logins) = out.get(&u.id) {
                req.hy2_out.insert(u.username.clone(), logins.clone());
            }
        }
    }
    (req, map)
}

/// The devices of one WireGuard / AmneziaWG key in a round. `rx` = what came from it since the last one.
fn key_devices(
    (uid, node, proto): (i64, &str, &str),
    st: &PeerStat,
    rx: i64,
    // the node's clock, and how far the panel's is ahead of it
    (node_now, skew): (i64, i64),
) -> Vec<Seen> {
    let one = |dev: &str, since: i64, last: i64| Seen {
        user: uid,
        node: node.to_string(),
        proto: proto.to_string(),
        dev: dev.to_string(),
        addrs: if dev.is_empty() {
            vec![]
        } else {
            vec![dev.to_string()]
        },
        since,
        last,
    };
    let t = node_now + skew;
    let real = places::all().real.moved(uid, node, proto, rx, t);
    if st.handshake <= 0 || node_now - st.handshake >= 180 {
        return vec![];
    }
    // one config on several devices: its address keeps changing between them (a phone that changes network
    // changes it once)
    let used: Vec<_> = st.eps.iter().filter(|e| node_now - e.last < 30).collect();
    if real && st.flips >= 3 && used.len() >= 2 {
        // a device is where it comes from, whatever port its app opens next time; two at one address are told apart by it
        let ip = |at: &str| at.rsplit_once(':').map_or(at, |x| x.0).to_string();
        let ips: HashSet<String> = used.iter().map(|e| ip(&e.at)).collect();
        let mut devs: std::collections::BTreeMap<String, Seen> = Default::default();
        for e in used {
            let dev = if ips.len() > 1 {
                ip(&e.at)
            } else {
                e.at.clone()
            };
            let (since, last) = (e.first + skew, e.last + skew);
            let d = devs.entry(dev).or_insert_with_key(|dev| Seen {
                addrs: vec![],
                ..one(dev, since, last)
            });
            d.since = d.since.min(since);
            d.last = d.last.max(last);
            d.addrs.push(e.at.clone());
        }
        return devs.into_values().collect();
    }
    // (a node from before 4.3 does not say when data last came: some time in this round)
    let last = if real { t - st.idle.unwrap_or(0) } else { 0 };
    vec![one("", 0, last)]
}

/// The Hysteria2 devices of a server in a round
fn hy2_devices(node: &str, resp: &SyncResp, by_name: &HashMap<String, i64>, now: i64) -> Vec<Seen> {
    let one = |uid: i64, dev: &str, since: i64, last: i64| Seen {
        user: uid,
        node: node.to_string(),
        proto: "hy2".to_string(),
        dev: dev.to_string(),
        addrs: vec![],
        since,
        last,
    };
    if let Some(logins) = &resp.hy2_dev {
        return logins
            .iter()
            .filter_map(|(name, v)| Some((by_name.get(name)?, v)))
            .flat_map(|(uid, v)| {
                v.iter()
                    .map(|l| one(*uid, &l.no, now - l.age, now - l.idle))
            })
            .collect();
    }
    // a node from before 4.3 cannot tell a user's devices apart (a session that never moved data is a ping)
    resp.hy2_online
        .iter()
        .filter(|(_, c)| **c > 0)
        .filter_map(|(name, _)| {
            let uid = *by_name.get(name)?;
            let (rx, tx) = resp.hy2.get(name).copied().unwrap_or_default();
            let moved = rx.max(0).saturating_add(tx.max(0));
            let real = places::all().real.moved(uid, node, "hy2", moved, now);
            Some(one(uid, "", 0, if real { now } else { 0 }))
        })
        .collect()
}

/// What a round adds: to the users' traffic, to the counters kept of it, and where it came from
#[derive(Default)]
struct Tally {
    add: HashMap<i64, i64>,
    /// the same bytes by where they came from ("server · protocol"), to say where a user who was already out of data or
    /// time still moved data
    by_src: HashMap<i64, Vec<(String, i64)>>,
    /// 3.85: the peers' new counters, saved with the users' traffic in one transaction at the end of the round
    /// (before, each was its own write: a failure between them counted bytes twice or never)
    peers: Vec<PeerWrite>,
    /// Hysteria2's counters as they were counted: (setting, value)
    cursors: Vec<(String, String)>,
}

impl Tally {
    /// Counts a server's answer: its keys (`mine` = the ones it was given), the ones it took off, and Hysteria2. Says
    /// what came from each of its keys since the last round.
    fn count(
        &mut self,
        app: &App,
        n: &Node,
        resp: &SyncResp,
        mine: &[(i64, String, String)],
        by_name: &HashMap<String, i64>,
    ) -> HashMap<String, i64> {
        let before = self.add.clone();
        let keys: HashSet<&str> = mine.iter().map(|x| x.2.as_str()).collect();
        // keys taken off this round: their last traffic still counts
        count_taken_off(app, &n.id, resp, &keys, &mut self.add, &mut self.peers);
        let mut came: HashMap<String, i64> = HashMap::new();
        let mut protos: Vec<(i64, String)> = vec![];
        for (uid, proto, key) in mine {
            let stats = if proto == "wg" { &resp.wg } else { &resp.awg };
            let Some(st) = stats.get(key) else { continue };
            let Some(p) = app.db.peer(*uid, &n.id, proto) else {
                continue;
            };
            let moved = peer_delta(st.rx, st.tx, p.rx, p.tx);
            if moved > 0 {
                protos.push((*uid, proto.clone()));
                add_to(&mut self.add, *uid, moved);
            }
            let (rx, tx) = (st.rx.max(0), st.tx.max(0));
            // (also when it went back: a server that was restarted counts from 0)
            if (rx, tx) != (p.rx, p.tx) {
                self.peers.push(PeerWrite {
                    uid: *uid,
                    node: n.id.clone(),
                    proto: proto.clone(),
                    rx,
                    tx,
                });
            }
            came.insert(key.clone(), peer_delta(st.rx, 0, p.rx, 0));
        }
        for uid in self.hy2(app, &n.id, resp, by_name) {
            protos.push((uid, "hy2".into()));
        }
        note_sources(&n.name, &protos, &before, &self.add, &mut self.by_src);
        came
    }

    /// Hysteria2's bytes since the last answer that was counted; the users who moved some
    fn hy2(
        &mut self,
        app: &App,
        node: &str,
        resp: &SyncResp,
        by_name: &HashMap<String, i64>,
    ) -> Vec<i64> {
        let new: Vec<(String, i64)> = match &resp.hy2_count {
            Some(cur) => {
                let key = format!("hy2_prev_{}", node);
                let prev: Counted = serde_json::from_str(&app.db.get(&key)).unwrap_or_default();
                let new = crate::counted::moved(&prev, resp.hy2_before.as_ref(), cur);
                if !new.is_empty() || prev.run != cur.run {
                    match serde_json::to_string(cur) {
                        Ok(v) => self.cursors.push((key, v)),
                        Err(e) => {
                            eprintln!("sync: Hysteria2's counters of {}: {}", node, e);
                            return vec![];
                        }
                    }
                }
                new
            }
            // a node from before 4.3 says what moved since the last question
            None => resp
                .hy2
                .iter()
                .map(|(name, (rx, tx))| (name.clone(), rx.max(&0).saturating_add(*tx.max(&0))))
                .collect(),
        };
        let mut who = vec![];
        for (name, bytes) in new {
            if let Some(uid) = by_name.get(&name).filter(|_| bytes > 0) {
                add_to(&mut self.add, *uid, bytes);
                who.push(*uid);
            }
        }
        who
    }
}

/// One sync round over every enabled node
pub async fn sync_all(app: &Arc<App>) {
    let _round = app.sync_lock.lock().await;
    let users = app.db.users();
    let by_name: HashMap<String, i64> = users.iter().map(|u| (u.username.clone(), u.id)).collect();
    let mut tally = Tally::default();
    // every device of this round
    let mut devices: Vec<Seen> = vec![];
    let mut answered: HashSet<String> = HashSet::new();
    // the servers whose Hysteria2 names every open login
    let mut lists: HashSet<(String, String)> = HashSet::new();

    let all_nodes = app.db.nodes();
    let enabled: HashSet<String> = all_nodes
        .iter()
        .filter(|n| n.enabled)
        .map(|n| n.id.clone())
        .collect();
    // a node whose VPN is switched off serves nobody: its users are taken off (an empty sync), so a
    // relay server keeps its ports free and an old peer cannot keep using it. These run beside the
    // enabled ones, with a short timeout: an unreachable one must not hold the round.
    let mut off_jobs = vec![];
    for n in all_nodes.iter().filter(|n| !n.enabled).cloned() {
        // the panel server's own info (version, services, load) stays fresh while its VPN is off too
        if n.id == "local" {
            db_log(
                app,
                "UPDATE nodes SET info=?1 WHERE id='local'",
                &[&local_info_async(app).await.to_string()],
            );
        }
        // once it is empty (or did not answer), checked again every 5 minutes
        {
            let mut g = off_checked().lock().unwrap_or_else(|e| e.into_inner());
            let last = g.get(&n.id).copied().unwrap_or(0);
            if (n.sync_state == "off" || !n.online) && last > 0 && now() - last < 300 {
                continue;
            }
            g.insert(n.id.clone(), now());
        }
        off_jobs.push(async move {
            // its cores stop too and their ports close: an empty list alone left them running, and even started the
            // ones that were switched off
            let empty = SyncReq {
                kcore: Some(serde_json::json!({})),
                off: crate::servers::ALL_CORES
                    .iter()
                    .map(|c| c.to_string())
                    .collect(),
                ..Default::default()
            };
            let local = n.id == "local";
            // 3.85: the answer carries the last counters of the users taken off: they are counted too
            let resp = if local {
                Some(crate::apply::apply_local(app, empty).await)
            } else {
                tokio::time::timeout(OFF_TIMEOUT, remote_sync(app, &n, &empty))
                    .await
                    .ok()
                    .and_then(|r| r.ok())
            };
            let ok = resp.is_some();
            let info = if ok && !local {
                tokio::time::timeout(
                    OFF_TIMEOUT,
                    remote_info(app, &n.address, &n.token, n.insecure),
                )
                .await
                .ok()
                .flatten()
            } else {
                None
            };
            (n, resp, info)
        });
    }
    // every server is asked at the same time: one that does not answer must not hold the round (traffic,
    // limits and who is online) for everyone else
    let mut jobs = vec![];
    for mut n in all_nodes.into_iter().filter(|n| n.enabled) {
        let local = n.id == "local";
        if local {
            let info = local_info_async(app).await.to_string();
            db_log(app, "UPDATE nodes SET info=?1 WHERE id='local'", &[&info]);
            n.info = info;
        }
        let (req, map) = desired_for(app, &places::all(), &users, &n);
        jobs.push(async move {
            let want = req.wg.len() + req.awg.len();
            let resp: Result<SyncResp, String> = if local {
                Ok(crate::apply::apply_local(app, req).await)
            } else {
                remote_sync(app, &n, &req).await
            };
            (n, map, want, resp)
        });
    }
    let (offs, results) = futures_util::future::join(
        futures_util::future::join_all(off_jobs),
        futures_util::future::join_all(jobs),
    )
    .await;
    for (n, resp, info) in offs {
        // "off" only once it really took the empty list
        let ok = resp.is_some();
        let state = if ok { "off" } else { "offline" };
        db_log(
            app,
            "UPDATE nodes SET online=?1, sync_state=?2 WHERE id=?3",
            &[&(ok as i64), &state, &n.id],
        );
        if let Some(info) = info {
            crate::srvtraffic::note(app, &format!("n:{}", n.id), &info["stats"]["net"]);
            db_log(
                app,
                "UPDATE nodes SET info=?1, last_sync=?2 WHERE id=?3",
                &[&info.to_string(), &now(), &n.id],
            );
        }
        if let Some(resp) = resp {
            tally.count(app, &n, &resp, &[], &by_name);
        }
        crate::live::set_vpn(&n.id, &n.name, vec![]);
    }
    // the servers in this round, by id
    let mut names: Vec<(String, String)> = vec![];
    for (n, map, want, resp) in results {
        let local = n.id == "local";
        let ok = resp.is_ok();
        names.push((n.id.clone(), n.name.clone()));
        crate::events::node_answer(&n.id, resp.as_ref().err().map(|e| e.as_str()));
        let state = match &resp {
            // a pin mismatch is not just "offline": it is logged and kept apart
            Err(e) if e.contains(crate::pin::MISMATCH) => "pin mismatch",
            Err(_) => "offline",
            Ok(r) => {
                let have = map
                    .iter()
                    .filter(|(_, proto, pk)| {
                        if proto == "wg" {
                            r.wg.contains_key(pk)
                        } else {
                            r.awg.contains_key(pk)
                        }
                    })
                    .count();
                if have == want {
                    "synced"
                } else {
                    "mismatch"
                }
            }
        };
        if ok {
            db_log(
                app,
                "UPDATE nodes SET online=1, last_sync=?1, sync_state=?2 WHERE id=?3",
                &[&now(), &state, &n.id],
            );
        } else {
            db_log(
                app,
                "UPDATE nodes SET online=0, sync_state=?1 WHERE id=?2",
                &[&state, &n.id],
            );
        }
        if !local && ok {
            // the server's info (CPU, memory, its network counters) is read beside the round, not in it: a
            // slow server must not hold the round, or a user who just ran out of data keeps going until it ends
            // (one read per server at a time)
            if let Some(reading) = Reading::start(&n.id) {
                let (a, n2) = (app.clone(), n.clone());
                tokio::spawn(async move {
                    // the mark goes when the task ends, however it ends
                    let _reading = reading;
                    if let Some(info) = remote_info(&a, &n2.address, &n2.token, n2.insecure).await {
                        crate::srvtraffic::note(&a, &format!("n:{}", n2.id), &info["stats"]["net"]);
                        db_log(
                            &a,
                            "UPDATE nodes SET info=?1 WHERE id=?2",
                            &[&info.to_string(), &n2.id],
                        );
                    }
                });
            }
        }
        let Ok(resp) = resp else {
            continue;
        };
        let came = tally.count(app, &n, &resp, &map, &by_name);
        // the node's own clock: its handshake and address times are by it (an older node sends none)
        let node_now = if resp.now > 0 { resp.now } else { now() };
        for (uid, proto, key) in &map {
            let stats = if proto == "wg" { &resp.wg } else { &resp.awg };
            if let Some(st) = stats.get(key) {
                devices.extend(key_devices(
                    (*uid, n.id.as_str(), proto.as_str()),
                    st,
                    came.get(key).copied().unwrap_or(0),
                    (node_now, now() - node_now),
                ));
            }
        }
        devices.extend(hy2_devices(&n.id, &resp, &by_name, now()));
        if resp.hy2_dev.is_some() {
            lists.insert((n.id.clone(), "hy2".to_string()));
        }
        answered.insert(n.id.clone());
    }
    // Xray counts like the others (its servers report every 5 seconds)
    let (xray, servers) = crate::xray::panel::devices(now());
    devices.extend(xray);
    answered.extend(servers);

    let limit_on = app.db.get("conn_limit_on") != "0";
    let max: HashMap<i64, i64> = users
        .iter()
        .map(|u| {
            let limited = limit_on && u.active();
            (u.id, if limited { u.max_conn } else { 0 })
        })
        .collect();
    let (changed, shown) = {
        let mut p = places::all();
        // a server switched off or removed: what it had goes at once (Xray servers by their reports)
        p.keep_nodes(|n| n.starts_with("x:") || enabled.contains(n));
        let round = Round {
            answered: &answered,
            lists: &lists,
            max: &max,
            now: now(),
        };
        (p.round(&devices, &round), p.shown(now()))
    };
    // what the panel shows as «connected now» is what was counted here
    for (id, name) in names {
        let here = shown
            .iter()
            .filter(|s| s.1 == id && answered.contains(&id))
            .map(|s| (s.0, s.2.clone()))
            .collect();
        crate::live::set_vpn(&id, &name, here);
    }
    crate::live::set_others(&shown);
    if changed {
        // a device was closed or let in again: the servers get it now, not in 30 seconds
        crate::api::spawn_sync(app);
    }

    // a user whose data ran out in this round is taken off every server now, not in the next round
    // (30 seconds of a fast download is hundreds of megabytes)
    let ran_out = users.iter().any(|u| {
        let add = tally.add.get(&u.id).copied().unwrap_or(0);
        u.active()
            && add > 0
            && !User {
                used_bytes: u.used_bytes + add,
                ..u.clone()
            }
            .active()
    });
    if ran_out {
        crate::api::spawn_sync(app);
    }
    // a user who has data and time again (renewed, reset) starts with a clean «after the limit»
    {
        let _one = after_limit_lock();
        let al = app.db.get("after_limit");
        if al.len() > 2 {
            if let Ok(serde_json::Value::Object(mut m)) =
                serde_json::from_str::<serde_json::Value>(&al)
            {
                let n = m.len();
                m.retain(|k, _| users.iter().any(|u| u.id.to_string() == *k && !u.active()));
                if m.len() != n {
                    app.db
                        .set("after_limit", &serde_json::Value::Object(m).to_string());
                }
            }
        }
    }
    let mut online: HashMap<i64, i64> = HashMap::new();
    for (uid, _, _, c) in &shown {
        *online.entry(*uid).or_default() += c;
    }
    let mut seen: HashMap<i64, i64> = HashMap::new();
    for d in &devices {
        let e = seen.entry(d.user).or_default();
        *e = (*e).max(d.last);
    }
    let mut user_writes: Vec<(i64, i64, i64, i64)> = vec![];
    for u in &users {
        let add = tally.add.get(&u.id).copied().unwrap_or(0);
        if add > 0 && !u.active() {
            for (src, b) in tally.by_src.get(&u.id).into_iter().flatten() {
                note_after_limit(app, u, src, *b);
            }
        }
        // (a phone that just changed its network is there twice for a moment: never more than its places)
        let on = online.get(&u.id).copied().unwrap_or(0);
        let on = match max.get(&u.id) {
            Some(m) if *m > 0 => on.min(*m),
            _ => on,
        };
        let last = seen.get(&u.id).copied().unwrap_or(0).max(u.last_seen);
        if add > 0 || on != u.online || last != u.last_seen {
            user_writes.push((u.id, add, on, last));
        }
    }
    if let Err(e) = save_round(app, &tally.peers, &tally.cursors, &user_writes) {
        // nothing of it was saved: the peers keep their old counters, so the next round counts these bytes again
        eprintln!("sync: the round's traffic was not saved: {}", e);
    }
}

/// when each switched-off node was last given its empty user list
fn off_checked() -> &'static std::sync::Mutex<HashMap<String, i64>> {
    static M: std::sync::OnceLock<std::sync::Mutex<HashMap<String, i64>>> =
        std::sync::OnceLock::new();
    M.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// A peer's new counters, as the node reported them
struct PeerWrite {
    uid: i64,
    node: String,
    proto: String,
    rx: i64,
    tx: i64,
}

/// The peers' counters, the cursors (setting, value) and the users' traffic (id, bytes added, online, last seen) of one
/// round, all or nothing
fn save_round(
    app: &App,
    peers: &[PeerWrite],
    cursors: &[(String, String)],
    users: &[(i64, i64, i64, i64)],
) -> Result<(), String> {
    if peers.is_empty() && cursors.is_empty() && users.is_empty() {
        return Ok(());
    }
    app.db.immediate(|c| {
        for (k, v) in cursors {
            c.execute(
                "INSERT INTO settings(k,v) VALUES(?1,?2) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
                rusqlite::params![k, v],
            )
            .map_err(|e| e.to_string())?;
        }
        for p in peers {
            c.execute("UPDATE peers SET rx=?1, tx=?2 WHERE user_id=?3 AND node_id=?4 AND proto=?5", rusqlite::params![p.rx, p.tx, p.uid, p.node, p.proto])
                .map_err(|e| e.to_string())?;
        }
        for (id, add, on, last) in users {
            c.execute("UPDATE users SET used_bytes=MIN(used_bytes+?1, 9223372036854775807), online=?2, last_seen=?3 WHERE id=?4", rusqlite::params![add, on, last, id])
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    })
}

/// A write whose failure is logged (node state and info: the next round writes them again)
fn db_log(app: &App, sql: &str, p: &[&dyn rusqlite::ToSql]) {
    if let Err(e) = app.db.exec(sql, p) {
        eprintln!(
            "sync: {}: {}",
            sql.split_whitespace().take(3).collect::<Vec<_>>().join(" "),
            e
        );
    }
}

/// Bytes a peer moved since the counters the panel kept. A node's counters start again from 0 (a reboot, the
/// key put back); a negative counter from a broken node is nothing, and the sum never wraps.
fn peer_delta(rx: i64, tx: i64, prev_rx: i64, prev_tx: i64) -> i64 {
    let total = rx.max(0).saturating_add(tx.max(0));
    let prev = prev_rx.max(0).saturating_add(prev_tx.max(0));
    if total >= prev {
        total - prev
    } else {
        total
    }
}

fn add_to(m: &mut HashMap<i64, i64>, uid: i64, b: i64) {
    if b > 0 {
        let e = m.entry(uid).or_default();
        *e = e.saturating_add(b);
    }
}

/// Traffic of the keys a node reports that are not (or no longer) given to it: taken off this round, their last
/// counters still count
fn count_taken_off(
    app: &App,
    node: &str,
    resp: &SyncResp,
    mine: &HashSet<&str>,
    add: &mut HashMap<i64, i64>,
    writes: &mut Vec<PeerWrite>,
) {
    for (proto, stats) in [("wg", &resp.wg), ("awg", &resp.awg)] {
        for (pk, st) in stats.iter().filter(|(k, _)| !mine.contains(k.as_str())) {
            let row: Result<Option<(i64, i64, i64)>, rusqlite::Error> = app.db.with(|c| {
                rusqlite::OptionalExtension::optional(c.query_row(
                    "SELECT user_id,rx,tx FROM peers WHERE node_id=?1 AND proto=?2 AND pubkey=?3",
                    rusqlite::params![node, proto, pk],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                ))
            });
            let (uid, prx, ptx) = match row {
                Ok(Some(x)) => x,
                Ok(None) => continue,
                Err(e) => {
                    eprintln!("sync: a peer of {} could not be read: {}", node, e);
                    continue;
                }
            };
            let delta = peer_delta(st.rx, st.tx, prx, ptx);
            if delta > 0 {
                add_to(add, uid, delta);
                writes.push(PeerWrite {
                    uid,
                    node: node.to_string(),
                    proto: proto.to_string(),
                    rx: st.rx.max(0),
                    tx: st.tx.max(0),
                });
            }
        }
    }
}

/// Where the bytes a node added this round came from ("server · protocols"), for «after the limit»
fn note_sources(
    node: &str,
    here: &[(i64, String)],
    before: &HashMap<i64, i64>,
    add: &HashMap<i64, i64>,
    by_src: &mut HashMap<i64, Vec<(String, i64)>>,
) {
    for (uid, b) in add.iter() {
        let d = b.saturating_sub(before.get(uid).copied().unwrap_or(0));
        if d > 0 {
            let protos: Vec<&str> = here
                .iter()
                .filter(|x| x.0 == *uid)
                .map(|x| x.1.as_str())
                .collect();
            by_src.entry(*uid).or_default().push((
                format!(
                    "{} · {}",
                    node,
                    if protos.is_empty() {
                        "?".to_string()
                    } else {
                        protos.join("+")
                    }
                ),
                d,
            ));
        }
    }
}

/// A server whose info is being read beside the round; one read per server at a time. The mark goes when this
/// is dropped (also when the task reading it panics, which before left the server never read again).
struct Reading(String);

impl Reading {
    fn set() -> std::sync::MutexGuard<'static, HashSet<String>> {
        static READING: std::sync::OnceLock<Mutex<HashSet<String>>> = std::sync::OnceLock::new();
        READING
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn start(id: &str) -> Option<Reading> {
        Self::set()
            .insert(id.to_string())
            .then(|| Reading(id.to_string()))
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        Self::set().remove(&self.0);
    }
}

/// `after_limit` is read, changed and written back by the round, the DNS counters and the panel: one at a time
fn after_limit_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

/// Data a user moved while already out of data, out of time or switched off (it should be close to
/// nothing: the last seconds before the servers took them off). Kept per user and source in
/// `after_limit` (the user's window in the panel shows it) and logged, so a server or protocol that
/// does not take such a user off is seen at once.
pub fn note_after_limit(app: &App, u: &User, src: &str, bytes: i64) {
    if bytes <= 0 {
        return;
    }
    let _one = after_limit_lock();
    let mut all: serde_json::Value =
        serde_json::from_str(&app.db.get("after_limit")).unwrap_or(serde_json::json!({}));
    if !all.is_object() {
        all = serde_json::json!({});
    }
    let k = u.id.to_string();
    let e = &mut all[&k];
    if !e.is_object() {
        *e = serde_json::json!({ "src": {} });
    }
    let was = e["src"][src].as_i64().unwrap_or(0);
    e["src"][src] = serde_json::json!(was.saturating_add(bytes));
    e["last"] = serde_json::json!(now());
    // only the users that still exist, at most 500
    if let Some(m) = all.as_object_mut() {
        if m.len() > 500 {
            let mut v: Vec<(String, i64)> = m
                .iter()
                .map(|(k, v)| (k.clone(), v["last"].as_i64().unwrap_or(0)))
                .collect();
            v.sort_by_key(|x| x.1);
            for (k, _) in v.iter().take(m.len() - 500) {
                m.remove(k);
            }
        }
    }
    app.db.set("after_limit", &all.to_string());
    eprintln!(
        "traffic after the limit: user {} ({}) moved {} bytes on {}",
        u.id, u.username, bytes, src
    );
}

/// Server `name` left the panel: what users moved on it after their limit is forgotten. True when something went
pub fn forget_after_limit(app: &App, name: &str) -> bool {
    if name.trim().is_empty() {
        return false;
    }
    let _one = after_limit_lock();
    let raw = app.db.get("after_limit");
    let Ok(serde_json::Value::Object(mut all)) = serde_json::from_str(&raw) else {
        return false;
    };
    let on_it = format!("{} · ", name);
    let mut any = false;
    all.retain(|_, e| {
        let Some(src) = e["src"].as_object_mut() else {
            return true;
        };
        let had = src.len();
        src.retain(|k, _| !k.starts_with(&on_it));
        any |= src.len() != had;
        !(had > 0 && src.is_empty())
    });
    if any {
        app.db
            .set("after_limit", &serde_json::Value::Object(all).to_string());
    }
    any
}

/// What a user moved after the limit, by source: { "src": { "<server · protocol>": bytes }, "last": time }
pub fn after_limit_of(app: &App, uid: i64) -> serde_json::Value {
    let all: serde_json::Value =
        serde_json::from_str(&app.db.get("after_limit")).unwrap_or(serde_json::json!({}));
    all[uid.to_string()].clone()
}

async fn remote_sync(app: &App, n: &Node, req: &SyncReq) -> Result<SyncResp, String> {
    // a sync answers within seconds; the self-signed client's long timeout is for updates
    let body = serde_json::to_vec(req).map_err(|e| e.to_string())?;
    let r = node_call(
        app,
        &n.id,
        &n.address,
        &n.token,
        n.insecure,
        reqwest::Method::POST,
        "/agent/sync",
        Some(body),
        SYNC_TIMEOUT,
        node_legacy(app, n),
    )
    .await?;
    if !r.status.is_success() {
        return Err(format!("the node answered {}", r.status));
    }
    r.json::<SyncResp>()
}

/// Nodes that were just told to update restart onto the new program: their info (and so the version the
/// panel shows) is read again every few seconds until they report `want`, not only at the next sync round.
pub fn refresh_after_update(app: &Arc<App>, mut nodes: Vec<Node>, want: &str) {
    if nodes.is_empty() {
        return;
    }
    let (a, want) = (app.clone(), want.to_string());
    tokio::spawn(async move {
        for _ in 0..15 {
            tokio::time::sleep(std::time::Duration::from_secs(6)).await;
            let mut left = vec![];
            for n in nodes {
                match remote_info(&a, &n.address, &n.token, n.insecure).await {
                    Some(info) => {
                        db_log(
                            &a,
                            "UPDATE nodes SET info=?1, online=1 WHERE id=?2",
                            &[&info.to_string(), &n.id],
                        );
                        if !want.is_empty() && info["version"].as_str() != Some(want.as_str()) {
                            left.push(n);
                        }
                    }
                    None => left.push(n),
                }
            }
            if left.is_empty() {
                break;
            }
            nodes = left;
        }
    });
}

/// Forever loop
pub async fn run(app: Arc<App>) {
    loop {
        // a panel being moved leaves the servers alone: the new panel takes over from the backup
        if crate::migrate::frozen() {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            continue;
        }
        sync_all(&app).await;
        let busy = places::all().busy();
        tokio::time::sleep(std::time::Duration::from_secs(if busy { 10 } else { 30 })).await;
    }
}

#[cfg(test)]
mod round_tests {
    use super::*;
    use crate::hy2meter::Login;
    use crate::wg::Ep;
    use std::collections::BTreeMap;

    fn node(app: &App) -> Node {
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online,endpoint_mode,accept_all) VALUES('n1','DE','https://a','','t',1,'panel',1)", &[]).unwrap();
        app.db.node("n1").unwrap()
    }

    /// The node's clock runs 100 seconds behind the panel's
    #[test]
    fn a_key_is_one_device_unless_two_take_it_from_each_other() {
        let at = |uid: i64, rx: i64, st: &PeerStat| {
            key_devices((uid, "kd", "wg"), st, rx, (9_900, 100))
                .into_iter()
                .map(|d| (d.dev, d.since, d.last))
                .collect::<Vec<_>>()
        };
        let ep = |a: &str, first: i64, last: i64| Ep {
            at: a.into(),
            first,
            last,
        };
        let mut st = PeerStat {
            handshake: 9_850,
            idle: Some(7),
            ..Default::default()
        };
        assert_eq!(at(-101, 5_000, &st), [("".to_string(), 0, 9_993)]);
        // nothing came: it is there and quiet
        assert_eq!(at(-101, 0, &st), [("".to_string(), 0, 0)]);
        // a phone that changed its network: still one
        st.eps = vec![ep("1.1.1.1:1", 9_000, 9_890), ep("2.2.2.2:2", 9_892, 9_899)];
        st.flips = 1;
        assert_eq!(at(-101, 5_000, &st).len(), 1);
        st.flips = 4;
        assert_eq!(
            at(-101, 5_000, &st),
            [
                ("1.1.1.1".to_string(), 9_100, 9_990),
                ("2.2.2.2".to_string(), 9_992, 9_999)
            ]
        );
        // the second one's app was started again: the same device from another port, and both ports are its addresses
        st.eps.push(ep("2.2.2.2:3", 9_895, 9_900));
        let d = key_devices((-101, "kd", "wg"), &st, 5_000, (9_900, 100));
        assert_eq!((d.len(), d[1].since, d[1].last), (2, 9_992, 10_000));
        assert_eq!(d[1].addrs, ["2.2.2.2:2", "2.2.2.2:3"]);
        // two phones in one home: only the port tells them apart
        st.eps = vec![
            ep("[2001:db8::1]:1", 9_000, 9_890),
            ep("[2001:db8::1]:2", 9_892, 9_899),
        ];
        let d = key_devices((-101, "kd", "wg"), &st, 5_000, (9_900, 100));
        assert_eq!((d.len(), d[1].dev.as_str()), (2, "[2001:db8::1]:2"));
        // an app's ping: a handshake and nothing else
        assert_eq!(at(-102, 180, &st)[0].2, 0);
        // a session that is over
        st.handshake = 9_700;
        assert!(at(-101, 5_000, &st).is_empty());
    }

    #[test]
    fn the_logins_of_hysteria_are_its_devices() {
        let by_name = HashMap::from([("ali".to_string(), -111i64)]);
        let l = |no: &str, age: i64, idle: i64| Login {
            no: no.into(),
            age,
            idle,
        };
        let new = SyncResp {
            hy2_dev: Some(HashMap::from([
                ("ali".to_string(), vec![l("0", 500, 90), l("1", 60, 2)]),
                ("gone".to_string(), vec![l("0", 5, 5)]),
            ])),
            ..Default::default()
        };
        let d: Vec<_> = hy2_devices("n1", &new, &by_name, 10_000)
            .into_iter()
            .map(|d| (d.user, d.dev, d.since, d.last))
            .collect();
        assert_eq!(
            d,
            [
                (-111, "0".to_string(), 9_500, 9_910),
                (-111, "1".to_string(), 9_940, 9_998)
            ]
        );
        // a node from before 4.3: one device while anything moves
        let old = |moved: i64| SyncResp {
            hy2: HashMap::from([("ali".to_string(), (moved, 0))]),
            hy2_online: HashMap::from([("ali".to_string(), 3)]),
            ..Default::default()
        };
        assert_eq!(hy2_devices("n1", &old(300), &by_name, 10_000)[0].last, 0);
        let d = hy2_devices("n1", &old(9_000), &by_name, 10_001);
        assert_eq!((d.len(), d[0].last), (1, 10_001));
    }

    #[test]
    fn hysterias_running_totals_count_once_also_after_a_lost_answer_and_a_restart() {
        let app = crate::test_app();
        let n = node(&app);
        let u = app
            .db
            .create_user("ali", 50.0, 30, 1, "hy2", "", "", 0)
            .unwrap();
        let by_name = HashMap::from([("ali".to_string(), u.id)]);
        let c = |run: &str, b: i64| {
            Some(Counted {
                run: run.into(),
                users: BTreeMap::from([("ali".to_string(), b)]),
            })
        };
        let round = |now: Option<Counted>, before: Option<Counted>| {
            let resp = SyncResp {
                hy2_count: now,
                hy2_before: before,
                // what a panel from before 4.3 would have read: not counted a second time
                hy2: HashMap::from([("ali".to_string(), (7, 7))]),
                ..Default::default()
            };
            let mut t = Tally::default();
            t.count(&app, &n, &resp, &[], &by_name);
            let users: Vec<_> = t.add.iter().map(|(id, b)| (*id, *b, 0, 0)).collect();
            save_round(&app, &t.peers, &t.cursors, &users).unwrap();
            app.db.user(u.id).unwrap().used_bytes
        };
        assert_eq!(round(c("p1", 100), None), 100);
        assert_eq!(round(c("p1", 100), None), 100);
        assert_eq!(round(c("p1", 250), None), 250);
        // Hysteria restarted: 50 more were counted before it, 5 after
        assert_eq!(round(c("p2", 5), c("p1", 300)), 305);
        assert_eq!(round(c("p2", 5), c("p1", 300)), 305);
        // a node from before 4.3 says what is new
        assert_eq!(round(None, None), 319);
    }

    #[test]
    fn a_server_that_was_restarted_counts_from_zero() {
        let app = crate::test_app();
        let n = node(&app);
        let u = app
            .db
            .create_user("wgone", 50.0, 30, 1, "wg", "", "", 0)
            .unwrap();
        app.db.exec("INSERT INTO peers(user_id,node_id,proto,privkey,pubkey,psk,ip) VALUES(?1,'n1','wg','k','PUBA','p','10.66.0.9')", &[&u.id]).unwrap();
        let mine = vec![(u.id, "wg".to_string(), "PUBA".to_string())];
        let round = |rx: i64, tx: i64| {
            let resp = SyncResp {
                wg: HashMap::from([(
                    "PUBA".to_string(),
                    PeerStat {
                        rx,
                        tx,
                        ..Default::default()
                    },
                )]),
                ..Default::default()
            };
            let mut t = Tally::default();
            let came = t.count(&app, &n, &resp, &mine, &HashMap::new());
            let users: Vec<_> = t.add.iter().map(|(id, b)| (*id, *b, 0, 0)).collect();
            save_round(&app, &t.peers, &t.cursors, &users).unwrap();
            (came["PUBA"], app.db.user(u.id).unwrap().used_bytes)
        };
        assert_eq!(round(3_000, 2_000), (3_000, 5_000));
        assert_eq!(round(0, 0), (0, 5_000));
        // more than before the restart: all of it is new
        assert_eq!(round(4_000, 2_000), (4_000, 11_000));
    }

    /// An account with more devices than places: what each server is told
    #[test]
    fn the_servers_hear_who_goes_on_and_who_does_not() {
        let app = crate::test_app();
        let n = node(&app);
        let u = app
            .db
            .create_user("full", 0.0, 30, 1, "hy2", "", "", 0)
            .unwrap();
        let ask = |p: &Places| {
            let (req, _) = desired_for(&app, p, &app.db.users(), &n);
            (
                req.hy2.values().any(|x| x == "full"),
                req.limits.get("full").copied(),
                req.hy2_cap.get("full").copied(),
                req.hy2_out.get("full").cloned(),
            )
        };
        let mut p = Places::default();
        // as many as come
        assert_eq!(ask(&p), (true, Some((0, 0)), None, None));
        let (answered, lists) = (HashSet::from(["n1".to_string()]), HashSet::new());
        let max = HashMap::from([(u.id, 1)]);
        let login = |no: &str, last: i64| Seen {
            user: u.id,
            node: "n1".into(),
            proto: "hy2".into(),
            dev: no.into(),
            last,
            ..Default::default()
        };
        for i in 1..=4 {
            let now = i * 30;
            let round = Round {
                answered: &answered,
                lists: &lists,
                max: &max,
                now,
            };
            p.round(&[login("0", now), login("1", now)], &round);
        }
        assert_eq!(
            ask(&p),
            (true, Some((1, 0)), Some(1), Some(vec!["1".to_string()]))
        );
    }
}

#[cfg(test)]
mod drain_tests {
    /// A drained server keeps the users it had, on every core, and takes no new one: not even one who
    /// opened the subscription (that made a key there, and a key was what «already there» meant)
    #[test]
    fn a_drained_server_takes_no_new_user() {
        let app = crate::test_app();
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online,endpoint_mode,accept_all) VALUES('n1','DE','https://a','','t',1,'panel',1)", &[]).unwrap();
        let old = app
            .db
            .create_user("old", 0.0, 30, 1, "hy2", "", "", 0)
            .unwrap();
        app.db
            .exec("UPDATE nodes SET drain=1 WHERE id='n1'", &[])
            .unwrap();
        let n = app.db.node("n1").unwrap();
        app.db.drain_changed(&n);
        let new = app
            .db
            .create_user("new", 0.0, 30, 1, "hy2", "", "", 0)
            .unwrap();
        let named = app
            .db
            .create_user("named", 0.0, 30, 1, "hy2", "n1", "", 0)
            .unwrap();
        // the new one opens its subscription: the drained server is not in it
        assert!(crate::api::user_nodes(&app, &new)
            .iter()
            .all(|x| x.id != "n1"));
        assert!(crate::api::user_nodes(&app, &old)
            .iter()
            .any(|x| x.id == "n1"));
        let (req, _) = super::desired_for(&app, &Default::default(), &app.db.users(), &n);
        let names: Vec<&String> = req.hy2.values().collect();
        assert!(
            names.contains(&&old.username)
                && names.contains(&&named.username)
                && !names.contains(&&new.username)
        );
        // its number goes to another user one day: no place on the drained server comes with it
        app.db.delete_user(old.id).unwrap();
        app.db.set("freed_numbers", "");
        let again = app
            .db
            .create_user("again", 0.0, 30, 1, "hy2", "", "", 0)
            .unwrap();
        assert_eq!(again.id, old.id);
        assert!(crate::api::user_nodes(&app, &again)
            .iter()
            .all(|x| x.id != "n1"));
        // drain off: everyone again
        app.db
            .exec("UPDATE nodes SET drain=0 WHERE id='n1'", &[])
            .unwrap();
        let n = app.db.node("n1").unwrap();
        app.db.drain_changed(&n);
        let (req, _) = super::desired_for(&app, &Default::default(), &app.db.users(), &n);
        assert!(req.hy2.values().any(|x| x == &new.username));
    }
}

#[cfg(test)]
mod after_limit_tests {
    #[test]
    fn notes_from_many_threads_at_once_are_all_kept() {
        let app = crate::test_app();
        let u = app
            .db
            .create_user("alrace", 0.5, 1, 1, "wg,xray", "", "", 0)
            .unwrap();
        let hs: Vec<_> = (0..8)
            .map(|i| {
                let (a, u) = (app.clone(), u.clone());
                std::thread::spawn(move || {
                    for _ in 0..25 {
                        super::note_after_limit(
                            &a,
                            &u,
                            if i % 2 == 0 { "DE · wg" } else { "TR · hy2" },
                            10,
                        );
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        let v = super::after_limit_of(&app, u.id);
        assert_eq!(
            (v["src"]["DE · wg"].as_i64(), v["src"]["TR · hy2"].as_i64()),
            (Some(1000), Some(1000))
        );
        // a huge count does not wrap around
        super::note_after_limit(&app, &u, "DE · wg", i64::MAX);
        assert_eq!(
            super::after_limit_of(&app, u.id)["src"]["DE · wg"].as_i64(),
            Some(i64::MAX)
        );
    }

    #[test]
    fn a_round_saves_its_counters_and_traffic_together_or_not_at_all() {
        use super::{save_round, PeerWrite};
        let app = crate::test_app();
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online,endpoint_mode,accept_all) VALUES('n1','DE','https://a','','t',1,'panel',1)", &[]).unwrap();
        let a = app
            .db
            .create_user("rnda", 10.0, 30, 1, "wg", "", "", 0)
            .unwrap();
        let b = app
            .db
            .create_user("rndb", 10.0, 30, 1, "wg", "", "", 0)
            .unwrap();
        app.db.exec("INSERT INTO peers(user_id,node_id,proto,privkey,pubkey,psk,ip) VALUES(?1,'n1','wg','k','PUBA','p','10.66.0.9')", &[&a.id]).unwrap();
        let peer = || app.db.peer(a.id, "n1", "wg").map(|p| (p.rx, p.tx));
        let used = |id: i64| app.db.user(id).map(|u| u.used_bytes);
        let writes = vec![PeerWrite {
            uid: a.id,
            node: "n1".into(),
            proto: "wg".into(),
            rx: 700,
            tx: 300,
        }];
        // the second user's write fails: the first one's counters must not move, or its bytes are lost for good
        app.db.exec(&format!("CREATE TRIGGER no_b BEFORE UPDATE ON users WHEN NEW.id={} BEGIN SELECT RAISE(ABORT,'refused'); END", b.id), &[]).unwrap();
        assert!(save_round(&app, &writes, &[], &[(a.id, 1000, 1, 5), (b.id, 50, 1, 5)]).is_err());
        assert_eq!((peer(), used(a.id)), (Some((0, 0)), Some(0)));
        app.db.exec("DROP TRIGGER no_b", &[]).unwrap();
        save_round(&app, &writes, &[], &[(a.id, 1000, 1, 5), (b.id, 50, 1, 5)]).unwrap();
        assert_eq!(
            (peer(), used(a.id), used(b.id)),
            (Some((700, 300)), Some(1000), Some(50))
        );
        // the total never wraps past the largest count
        app.db
            .exec(
                "UPDATE users SET used_bytes=?1 WHERE id=?2",
                &[&(i64::MAX - 5), &a.id],
            )
            .unwrap();
        save_round(&app, &[], &[], &[(a.id, 100, 1, 5)]).unwrap();
        assert_eq!(used(a.id), Some(i64::MAX));
    }

    #[test]
    fn broken_counters_never_count_negative_or_wrap() {
        use super::peer_delta;
        assert_eq!(peer_delta(500, 500, 200, 300), 500);
        // the node's counters started again from 0
        assert_eq!(peer_delta(100, 0, 5000, 5000), 100);
        // a negative counter is nothing, not bytes taken back
        assert_eq!(peer_delta(-1_000_000, 10, 0, 0), 10);
        assert_eq!(peer_delta(i64::MAX, i64::MAX, 0, 0), i64::MAX);
        let mut m = std::collections::HashMap::new();
        super::add_to(&mut m, 1, i64::MAX);
        super::add_to(&mut m, 1, 5);
        super::add_to(&mut m, 2, -7);
        assert_eq!((m.get(&1), m.get(&2)), (Some(&i64::MAX), None));
    }

    #[test]
    fn a_server_is_read_by_one_task_at_a_time_even_when_one_panics() {
        use super::Reading;
        let r = Reading::start("rd-1").unwrap();
        assert!(Reading::start("rd-1").is_none());
        assert!(std::thread::spawn(move || {
            let _r = r;
            panic!("reading failed");
        })
        .join()
        .is_err());
        // the mark went with the task
        assert!(Reading::start("rd-1").is_some());
    }

    #[test]
    fn data_after_the_end_is_kept_by_source_and_goes_when_renewed() {
        let app = crate::test_app();
        let u = app
            .db
            .create_user("trial1", 0.5, 1, 1, "wg,xray", "", "", 0)
            .unwrap();
        super::note_after_limit(&app, &u, "Germany · wg", 1000);
        super::note_after_limit(&app, &u, "Germany · wg", 500);
        super::note_after_limit(&app, &u, "Turkey · xray", 0);
        let v = super::after_limit_of(&app, u.id);
        assert_eq!(v["src"]["Germany · wg"], 1500);
        assert!(v["src"]["Turkey · xray"].is_null());
        // xray / DNS counters name the server and protocol of their key
        app.db
            .exec(
                "UPDATE users SET used_bytes=?1 WHERE id=?2",
                &[&(1i64 << 30), &u.id],
            )
            .unwrap();
        for b in [0, 700] {
            crate::xray::usage::count_report(
                &app,
                "xray_prev_de1",
                &serde_json::json!({ "run": "r", "users": { u.id.to_string(): [b] } }),
            );
        }
        assert_eq!(super::after_limit_of(&app, u.id)["src"]["de1 · xray"], 700);
        // an active user's counters are not noted
        let ok = app
            .db
            .create_user("paid1", 50.0, 30, 1, "xray", "", "", 0)
            .unwrap();
        for b in [0, 700] {
            crate::xray::usage::count_report(
                &app,
                "xray_prev_de1",
                &serde_json::json!({ "run": "r", "users": { ok.id.to_string(): [b] } }),
            );
        }
        assert!(super::after_limit_of(&app, ok.id).is_null());
    }
}

#[cfg(test)]
mod hy2_code_tests {
    /// 3.85.2: a node gets every Hysteria2 user's derived password and only a digest of the account code; a login with
    /// the code of a link from before 3.51 still names its user, the digest itself or a wrong code names nobody
    #[test]
    fn a_node_never_gets_the_account_code() {
        let app = crate::test_app();
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online,endpoint_mode,accept_all) VALUES('n1','DE','https://a','','t',1,'panel',1)", &[]).unwrap();
        let u = app
            .db
            .create_user("ali", 0.0, 30, 1, "hy2", "", "", 0)
            .unwrap();
        let n = app.db.node("n1").unwrap();
        let (req, _) = super::desired_for(&app, &Default::default(), &app.db.users(), &n);
        let wire = serde_json::to_string(&req).unwrap();
        assert!(!wire.contains(&u.code), "the account code went to the node");
        let pass = crate::creds::hy2_pass(&u);
        assert_eq!(
            crate::hy2::allowed_name(&req.hy2, &pass).as_deref(),
            Some("ali")
        );
        assert_eq!(
            crate::hy2::allowed_name(&req.hy2, &u.code).as_deref(),
            Some("ali")
        );
        let digest = crate::hy2::code_key(&u.code);
        assert!(req.hy2.contains_key(&digest));
        for wrong in [
            digest.as_str(),
            "",
            "123456789012345678901234567890123456789",
        ] {
            assert_eq!(crate::hy2::allowed_name(&req.hy2, wrong), None, "{}", wrong);
        }
    }
}
