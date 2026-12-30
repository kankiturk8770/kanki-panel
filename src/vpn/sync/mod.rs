//! The panel's side of its VPN servers: every round each of them gets its users and answers with what they moved. One round
//! at a time (`sync_lock`), so traffic is never counted twice.
use crate::apply::{local_info_async, SyncReq, SyncResp};
use crate::db::{Node, NodePeers, SyncPeer, User};
use crate::nodecall::{node_call, node_legacy, remote_info, OFF_TIMEOUT, SYNC_TIMEOUT};
use crate::places::{self, Places, Round, Seen};
use crate::util::now;
use crate::wg::{PeerSpec, PeerStat};
use crate::App;
use std::collections::{hash_map::Entry, HashMap, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

mod limits;
mod tally;
#[cfg(test)]
mod tests;

pub use limits::*;
use tally::*;

/// Does this address (of a WireGuard / AmneziaWG key) stand for a tunnel and not for a device? `own` = the addresses of the
/// panel's servers (`agents::own_ips`)
fn through_tunnel(at: &str, own: &HashSet<IpAddr>) -> bool {
    crate::connlimit::own_address(at).is_none_or(|a| own.contains(&a.ip()))
}

/// What server `n` should have: its users on each of its cores, and what the places of their accounts allow there. With
/// it the keys it gets, (user, protocol, public key), and every peer of the server as the panel has it now: the round
/// counts by these and reads none of them again (only a round changes their counters)
fn desired_for(
    app: &App,
    places: &Places,
    users: &[User],
    n: &Node,
    own: &HashSet<IpAddr>,
) -> (SyncReq, Vec<(i64, String, String)>, NodePeers) {
    let mut peers = app.db.node_peers(&n.id);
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
                .filter(|(_, at)| !through_tunnel(at, own))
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
            let p = match peers.entry((u.id, proto.to_string())) {
                Entry::Occupied(p) => Some(p.into_mut()),
                // new on this server: its keys are made now
                Entry::Vacant(e) => app
                    .db
                    .ensure_peer(u.id, &n.id, proto)
                    .map(|p| e.insert(SyncPeer::from(p))),
            };
            if let Some(p) = p {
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
                map.push((u.id, proto.to_string(), p.pubkey.clone()));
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
    (req, map, peers)
}

/// The devices of one WireGuard / AmneziaWG key in a round. `rx` = what came from it since the last one. What comes through
/// a tunnel (`through_tunnel`) is one device without an address: the tunnel opens a new port for every flow, so neither can
/// its ports be counted nor may one be blocked.
fn key_devices(
    (uid, node, proto): (i64, &str, &str),
    st: &PeerStat,
    rx: i64,
    // the node's clock, and how far the panel's is ahead of it
    (node_now, skew): (i64, i64),
    own: &HashSet<IpAddr>,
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
        let ip = |at: &str| {
            if through_tunnel(at, own) {
                return String::new();
            }
            at.rsplit_once(':').map_or(at, |x| x.0).to_string()
        };
        let ips: HashSet<String> = used.iter().map(|e| ip(&e.at)).collect();
        let mut devs: std::collections::BTreeMap<String, Seen> = Default::default();
        for e in used {
            let from = ip(&e.at);
            let dev = if ips.len() > 1 || from.is_empty() {
                from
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
            if !d.dev.is_empty() {
                d.addrs.push(e.at.clone());
            }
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

/// One sync round over every enabled node
pub async fn sync_all(app: &Arc<App>) {
    let _round = app.sync_lock.lock().await;
    // the accounts or the servers cannot be read: every server keeps the users it has until they can
    let (users, all_nodes) = match (app.db.read_users(), app.db.read_nodes()) {
        (Ok(u), Ok(n)) => (u, n),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("sync: no server is asked in this round: {}", e);
            return;
        }
    };
    let by_name: HashMap<String, i64> = users.iter().map(|u| (u.username.clone(), u.id)).collect();
    let mut tally = Tally::default();
    // every device of this round
    let mut devices: Vec<Seen> = vec![];
    let mut answered: HashSet<String> = HashSet::new();
    // the servers whose Hysteria2 names every open login
    let mut lists: HashSet<(String, String)> = HashSet::new();

    let enabled: HashSet<String> = all_nodes
        .iter()
        .filter(|n| n.enabled)
        .map(|n| n.id.clone())
        .collect();
    off_checked()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|id, _| all_nodes.iter().any(|n| n.id == *id));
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
    let own = crate::agents::own_ips(app);
    let mut jobs = vec![];
    for mut n in all_nodes.into_iter().filter(|n| n.enabled) {
        let local = n.id == "local";
        if local {
            let info = local_info_async(app).await.to_string();
            db_log(app, "UPDATE nodes SET info=?1 WHERE id='local'", &[&info]);
            n.info = info;
        }
        let (req, map, peers) = desired_for(app, &places::all(), &users, &n, &own);
        jobs.push(async move {
            let want = req.wg.len() + req.awg.len();
            let resp: Result<SyncResp, String> = if local {
                Ok(crate::apply::apply_local(app, req).await)
            } else {
                remote_sync(app, &n, &req).await
            };
            (n, map, peers, want, resp)
        });
    }
    let (offs, results) = futures_util::future::join(
        futures_util::future::join_all(off_jobs),
        futures_util::future::join_all(jobs),
    )
    .await;
    // a server that was deleted while the round ran: what its users moved still counts, nothing else of it is noted (it
    // came back as a server that does not answer, and its traffic history was written again)
    let deleted = |id: &str| id != "local" && app.db.node(id).is_none();
    for (n, resp, info) in offs {
        if deleted(&n.id) {
            if let Some(resp) = resp {
                tally.count_off(app, &n, &resp, &by_name);
            }
            continue;
        }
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
            tally.count_off(app, &n, &resp, &by_name);
        }
        crate::live::set_vpn(&n.id, &n.name, vec![]);
    }
    // the servers in this round, by id
    let mut names: Vec<(String, String)> = vec![];
    for (n, map, peers, want, resp) in results {
        if deleted(&n.id) {
            if let Ok(resp) = resp {
                tally.count(app, &n, &resp, &map, &by_name, &peers);
            }
            continue;
        }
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
                        if a.db.node(&n2.id).is_none() {
                            return;
                        }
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
        let came = tally.count(app, &n, &resp, &map, &by_name, &peers);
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
                    &own,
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

    let limit_on = app.db.conn_limit_on();
    let max: HashMap<i64, i64> = users
        .iter()
        .map(|u| (u.id, u.places(limit_on && u.active())))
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
    keep_after_limit(app, &users);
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
        return Err(r.refused());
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
