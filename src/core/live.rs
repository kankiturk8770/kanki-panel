//! Who is connected right now, and with what: (protocol, server) per user.
//! Exactly what the connection count of the account counts (`sync.rs`): VPN servers report it on every
//! sync round (WireGuard / AmneziaWG handshakes, Hysteria2 sessions), and the
//! same round's Xray devices. So «connected now» and «connections n / max» never disagree.
//! Kanki DNS is not a connection (it never counts): it is not listed here.
//! Kept in memory only; a panel restart starts empty and fills again within a sync round.
use crate::util::now;
use crate::App;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// A VPN server's last report: (time, server name, [(user id, protocol)])
type VpnSeen = (i64, String, Vec<(i64, String)>);

fn vpn() -> &'static Mutex<HashMap<String, VpnSeen>> {
    static S: OnceLock<Mutex<HashMap<String, VpnSeen>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// How long a report counts. Sync rounds run every few seconds to a minute, so a server that stops
/// answering drops out of "connected now" after this.
const VPN_FRESH: i64 = 300;
/// the Xray list of the last sync round (rounds run every 10 to 30 seconds)
const OTHERS_FRESH: i64 = 120;

/// A VPN server's connections from this sync round (replaces its previous list).
pub fn set_vpn(node_id: &str, node_name: &str, conns: Vec<(i64, String)>) {
    vpn()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(node_id.to_string(), (now(), node_name.to_string(), conns));
}

/// The Xray devices of this sync round: (user, "x:<server>", protocol, devices)
fn others() -> &'static Mutex<(i64, Vec<(i64, String, String, i64)>)> {
    static S: OnceLock<Mutex<(i64, Vec<(i64, String, String, i64)>)>> = OnceLock::new();
    S.get_or_init(|| Mutex::new((0, vec![])))
}

/// The Xray devices the sync round counted (the VPN servers come through `set_vpn`).
pub fn set_others(units: &[(i64, String, String, i64)]) {
    let v = units
        .iter()
        .filter(|u| u.1.starts_with("x:") || u.1.starts_with("kp:"))
        .cloned()
        .collect();
    *others().lock().unwrap_or_else(|e| e.into_inner()) = (now(), v);
}

/// A removed server must not keep showing users as connected.
pub fn forget(node_id: &str) {
    vpn()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(node_id);
}

/// user id -> [(protocol, server)]
/// (protocol, server name, exit country code, through a tunnel)
type Conn = (String, String, String, bool);
type UserServers = HashMap<i64, Vec<Conn>>;

/// user id -> [(protocol, server)], built at most every few seconds (shared, never copied whole)
type Built = (i64, std::sync::Arc<UserServers>);

fn cache() -> &'static Mutex<Built> {
    static S: OnceLock<Mutex<Built>> = OnceLock::new();
    S.get_or_init(|| Mutex::new((0, std::sync::Arc::new(HashMap::new()))))
}

fn build(app: &App) -> UserServers {
    let t = now();
    let mut m: UserServers = HashMap::new();
    let mut add = |uid: i64, p: &str, s: &str, cc: &str, tun: bool| {
        let v = m.entry(uid).or_default();
        if !v.iter().any(|(a, b, _, _)| a == p && b == s) {
            v.push((p.to_string(), s.to_string(), cc.to_string(), tun));
        }
    };
    // the fresh reports are copied out first: the database is read with the reports unlocked, so a sync
    // round reporting meanwhile never waits for this
    let fresh: Vec<(String, VpnSeen)> = vpn()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(_, v)| t - v.0 <= VPN_FRESH)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (nid, (_, name, conns)) in &fresh {
        // the real exit of the server, and whether its configs go through an Iran tunnel (from how the
        // server is set up: the panel does not see which address a phone used), once per server
        let cc = crate::exitgeo::fields(app, nid)["exit_cc"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let tun = app
            .db
            .node(nid)
            .is_some_and(|n| crate::direct::through_tunnel(app, &n));
        for (uid, p) in conns {
            add(*uid, p, name, &cc, tun);
        }
    }
    let names = crate::agents::server_names(app);
    let name_of = |sid: &str| -> String {
        if sid == "local" {
            // the same name the Xray page shows for the panel server
            app.env
                .get("LOCAL_NAME")
                .cloned()
                .filter(|x| !x.is_empty())
                .unwrap_or_else(|| "Main".into())
        } else {
            names.get(sid).cloned().unwrap_or_else(|| sid.to_string())
        }
    };
    let (at, list) = others().lock().unwrap_or_else(|e| e.into_inner()).clone();
    if t - at <= OTHERS_FRESH {
        for (uid, node, p, _) in list {
            if let Some(sid) = node.strip_prefix("x:") {
                // where the Xray server's traffic leaves (its own place, or the server it all goes on to)
                let cc = crate::exitgeo::fields(app, &crate::exitgeo::xray_key(sid))["exit_cc"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                add(uid, &p, &name_of(sid), &cc, false);
            } else if let Some(sid) = node.strip_prefix("kp:") {
                let cc = crate::exitgeo::fields(app, sid)["exit_cc"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                add(uid, &p, &name_of(sid), &cc, false);
            }
        }
    }
    for v in m.values_mut() {
        v.sort();
    }
    m
}

/// Who is connected right now, taken once for a request: asked for any number of users, it locks nothing more
pub struct Snapshot(std::sync::Arc<UserServers>);

impl Snapshot {
    /// The connections of one user: [{ "p": protocol, "s": server }]
    pub fn of(&self, uid: i64) -> Value {
        let conns = self.0.get(&uid).map_or(&[][..], |v| v);
        conns
            .iter()
            .map(|(p, s, cc, tun)| json!({ "p": p, "s": s, "cc": cc, "t": tun }))
            .collect()
    }

    /// Whether this user has any connection
    pub fn has(&self, uid: i64) -> bool {
        self.0.get(&uid).is_some_and(|v| !v.is_empty())
    }
}

pub fn snapshot(app: &App) -> Snapshot {
    let t = now();
    let (at, mut m) = cache().lock().unwrap_or_else(|e| e.into_inner()).clone();
    if t - at >= 3 {
        // built with the cache unlocked: a slow build never holds up a caller that finds the list fresh
        m = std::sync::Arc::new(build(app));
        let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
        if c.0 <= t {
            *c = (t, m.clone());
        }
    }
    Snapshot(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_report_replaces_the_previous_one() {
        set_vpn(
            "live-test-node",
            "Germany",
            vec![(1, "hy2".into()), (2, "wg".into())],
        );
        set_vpn("live-test-node", "Germany", vec![(2, "awg".into())]);
        let g = vpn().lock().unwrap_or_else(|e| e.into_inner());
        let (_, name, conns) = g.get("live-test-node").unwrap();
        assert_eq!(name, "Germany");
        assert_eq!(conns, &vec![(2, "awg".to_string())]);
    }

    /// every fresh report of a server lands in the list of each of its users, with the server's name
    #[test]
    fn reports_reach_each_user() {
        let app = crate::test_app();
        set_vpn(
            "live-test-build",
            "Sweden",
            vec![(901, "wg".into()), (902, "hy2".into()), (901, "awg".into())],
        );
        let m = build(&app);
        let of = |u: i64| {
            m.get(&u).map(|v| {
                v.iter()
                    .map(|(p, s, _, t)| (p.clone(), s.clone(), *t))
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(
            of(901),
            Some(vec![
                ("awg".into(), "Sweden".into(), false),
                ("wg".into(), "Sweden".into(), false)
            ])
        );
        assert_eq!(of(902), Some(vec![("hy2".into(), "Sweden".into(), false)]));
        forget("live-test-build");
        assert!(!build(&app).contains_key(&902));
    }

    #[test]
    fn a_removed_server_is_forgotten() {
        set_vpn("live-test-gone", "Finland", vec![(5, "hy2".into())]);
        forget("live-test-gone");
        assert!(vpn()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get("live-test-gone")
            .is_none());
    }
}
