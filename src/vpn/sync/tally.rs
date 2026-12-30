//! The traffic of a round, written once
use super::*;

/// What a round adds: to the users' traffic, to the counters kept of it, and where it came from
#[derive(Default)]
pub(super) struct Tally {
    pub(super) add: HashMap<i64, i64>,
    /// the same bytes by where they came from ("server · protocol"), to say where a user who was already out of data or
    /// time still moved data
    pub(super) by_src: HashMap<i64, Vec<(String, i64)>>,
    /// 3.85: the peers' new counters, saved with the users' traffic in one transaction at the end of the round
    /// (before, each was its own write: a failure between them counted bytes twice or never)
    pub(super) peers: Vec<PeerWrite>,
    /// Hysteria2's counters as they were counted: (setting, value)
    pub(super) cursors: Vec<(String, String)>,
}

impl Tally {
    /// Counts the answer of a server that was given nobody: the last bytes of the keys it took off
    pub(super) fn count_off(
        &mut self,
        app: &App,
        n: &Node,
        resp: &SyncResp,
        by_name: &HashMap<String, i64>,
    ) {
        // (most have none left)
        let peers = if resp.wg.is_empty() && resp.awg.is_empty() {
            NodePeers::default()
        } else {
            app.db.node_peers(&n.id)
        };
        self.count(app, n, resp, &[], by_name, &peers);
    }

    /// Counts a server's answer: its keys (`mine` = the ones it was given), the ones it took off, and Hysteria2. `peers` =
    /// the server's peers with their counters of the last round. Says what came from each of its keys since then.
    pub(super) fn count(
        &mut self,
        app: &App,
        n: &Node,
        resp: &SyncResp,
        mine: &[(i64, String, String)],
        by_name: &HashMap<String, i64>,
        peers: &NodePeers,
    ) -> HashMap<String, i64> {
        let before = self.add.clone();
        let keys: HashSet<&str> = mine.iter().map(|x| x.2.as_str()).collect();
        // keys taken off this round: their last traffic still counts
        count_taken_off(&n.id, peers, resp, &keys, &mut self.add, &mut self.peers);
        let mut came: HashMap<String, i64> = HashMap::new();
        let mut protos: Vec<(i64, String)> = vec![];
        for (uid, proto, key) in mine {
            let stats = if proto == "wg" { &resp.wg } else { &resp.awg };
            let Some(st) = stats.get(key) else { continue };
            let Some(p) = peers.get(&(*uid, proto.clone())) else {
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
    pub(super) fn hy2(
        &mut self,
        app: &App,
        node: &str,
        resp: &SyncResp,
        by_name: &HashMap<String, i64>,
    ) -> Vec<i64> {
        let new: Vec<(String, i64)> = match &resp.hy2_count {
            Some(cur) => {
                let key = format!("hy2_prev_{}", node);
                let prev = crate::counted::cursor(app, &key);
                let new = prev.as_ref().map_or_else(Vec::new, |p| {
                    crate::counted::moved(p, resp.hy2_before.as_ref(), cur)
                });
                if !new.is_empty() || prev.is_none_or(|p| p.run != cur.run) {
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

/// when each switched-off node was last given its empty user list
pub(super) fn off_checked() -> &'static std::sync::Mutex<HashMap<String, i64>> {
    static M: std::sync::OnceLock<std::sync::Mutex<HashMap<String, i64>>> =
        std::sync::OnceLock::new();
    M.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// A peer's new counters, as the node reported them
pub(super) struct PeerWrite {
    pub(super) uid: i64,
    pub(super) node: String,
    pub(super) proto: String,
    pub(super) rx: i64,
    pub(super) tx: i64,
}

/// The peers' counters, the cursors (setting, value) and the users' traffic (id, bytes added, online, last seen) of one
/// round, all or nothing
pub(super) fn save_round(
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
pub(super) fn db_log(app: &App, sql: &str, p: &[&dyn rusqlite::ToSql]) {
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
pub(super) fn peer_delta(rx: i64, tx: i64, prev_rx: i64, prev_tx: i64) -> i64 {
    let total = rx.max(0).saturating_add(tx.max(0));
    let prev = prev_rx.max(0).saturating_add(prev_tx.max(0));
    if total >= prev {
        total - prev
    } else {
        total
    }
}

pub(super) fn add_to(m: &mut HashMap<i64, i64>, uid: i64, b: i64) {
    if b > 0 {
        let e = m.entry(uid).or_default();
        *e = e.saturating_add(b);
    }
}

/// Traffic of the keys a node reports that are not (or no longer) given to it: taken off this round, their last
/// counters still count
pub(super) fn count_taken_off(
    node: &str,
    peers: &NodePeers,
    resp: &SyncResp,
    mine: &HashSet<&str>,
    add: &mut HashMap<i64, i64>,
    writes: &mut Vec<PeerWrite>,
) {
    for (proto, stats) in [("wg", &resp.wg), ("awg", &resp.awg)] {
        let off: Vec<_> = stats
            .iter()
            .filter(|(k, _)| !mine.contains(k.as_str()))
            .collect();
        if off.is_empty() {
            continue;
        }
        let by_key: HashMap<&str, (i64, &SyncPeer)> = peers
            .iter()
            .filter(|((_, p), _)| p == proto)
            .map(|((uid, _), p)| (p.pubkey.as_str(), (*uid, p)))
            .collect();
        for (pk, st) in off {
            let Some((uid, p)) = by_key.get(pk.as_str()).copied() else {
                continue;
            };
            let delta = peer_delta(st.rx, st.tx, p.rx, p.tx);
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
pub(super) fn note_sources(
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
