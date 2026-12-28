//! How much traffic every server really used (3.45.0): one row per server in the traffic page.
//!
//! What is counted is the server's network card (`admin::nic_sample`), not the users' counters: a
//! user behind a tunnel goes Iran server -> tunnel -> foreign server, so the same bytes cross both
//! machines (and both datacenters bill them), while the user's own counter sees them once. The card
//! sees all of it: VPN users, every tunnel in and out, Xray, DNS, the panel itself.
//!
//! Every server sends its card's counters since boot (the agent with each report, a VPN node in its
//! info, the panel server reads its own). The panel keeps the last sample of each and adds the
//! difference to the server's total and to the day (Tehran time). A reboot starts the counters at 0
//! again (the boot id changes): everything since that boot is added. A counter that went back
//! without a reboot (the card came back) is taken from 0 too. The first sample of a server, a
//! changed card and a jump no card can make are only a new starting point, never counted.
//!
//! A machine with both a VPN node and an agent reports the same card twice: only one of the two is
//! shown (the one counting longer), so nothing is counted twice.

use crate::guard;
use crate::util::now;
use crate::App;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

const KEY: &str = "srv_traffic";
/// after the card's name in the store: its counter is without the network's own noise (`nic`)
const CLEAN: &str = "#ip";
/// Tehran is UTC+3:30 all year
const TEHRAN: i64 = 3 * 3600 + 1800;
/// days kept for the table (today, 7 and 30 days)
const KEEP_DAYS: i64 = 62;
/// a server not heard from this long is dropped from the store
const FORGET: i64 = 120 * 86400;
/// a counter this little below the last one on the same boot is the same counter read a moment apart (`nic` puts it
/// together from several kernel counters), not one that started again from 0
const SLIP: u64 = 64 << 20;
/// faster than this (bytes a second, 25 Gbit/s) no card moves: such a jump is a new starting point
const MAX_RATE: f64 = 25e9 / 8.0;

/// What is known of one source ("local", "a:<agent id>", "n:<node id>")
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Src {
    /// the last sample: card, boot id, counters, when
    pub nic: String,
    pub boot: String,
    pub rx: u64,
    pub tx: u64,
    pub at: i64,
    /// counted since
    pub since: i64,
    /// counted in all, received and sent
    pub trx: u64,
    pub ttx: u64,
    /// Tehran day number -> (received, sent)
    pub days: BTreeMap<i64, (u64, u64)>,
    /// bytes a second between the last two samples
    pub rrx: f64,
    pub rtx: f64,
}

pub fn day_of(t: i64) -> i64 {
    (t + TEHRAN).div_euclid(86400)
}

impl Src {
    /// one sample of the card at time `t`; true when something changed
    pub fn note(&mut self, nic: &str, boot: &str, rx: u64, tx: u64, t: i64) -> bool {
        if self.since == 0 {
            *self = Src {
                nic: nic.into(),
                boot: boot.into(),
                rx,
                tx,
                at: t,
                since: t,
                ..Default::default()
            };
            return true;
        }
        if nic == self.nic && boot == self.boot && rx == self.rx && tx == self.tx {
            // the same sample again (an agent sends its cached one with every report)
            return false;
        }
        let gap = (t - self.at).max(0);
        let same = nic == self.nic && boot == self.boot;
        let steady = |now: u64, last: u64| {
            if same && now < last && last - now < SLIP && last - now < last / 2 {
                last
            } else {
                now
            }
        };
        let (rx, tx) = (steady(rx, self.rx), steady(tx, self.tx));
        // what boot alone would not explain (a bad or foreign sample): a new starting point only
        let room = (gap.max(1) as f64 + 60.0) * MAX_RATE;
        // each counter on its own: one that went back started again from 0 (a 32-bit counter wrapped, the
        // card came back), while the other one still counts on
        let delta = |now: u64, last: u64| -> u64 {
            if nic != self.nic {
                // another card: its counters say nothing about the old one
                0
            } else if boot != self.boot || now < last {
                now
            } else if (now - last) as f64 > room {
                0
            } else {
                now - last
            }
        };
        let (drx, dtx) = (delta(rx, self.rx), delta(tx, self.tx));
        if drx > 0 || dtx > 0 {
            self.trx = self.trx.saturating_add(drx);
            self.ttx = self.ttx.saturating_add(dtx);
            let d = self.days.entry(day_of(t)).or_default();
            d.0 = d.0.saturating_add(drx);
            d.1 = d.1.saturating_add(dtx);
        }
        if gap > 0 && same {
            self.rrx = drx as f64 / gap as f64;
            self.rtx = dtx as f64 / gap as f64;
        } else {
            self.rrx = 0.0;
            self.rtx = 0.0;
        }
        self.nic = nic.into();
        self.boot = boot.into();
        self.rx = rx;
        self.tx = tx;
        self.at = t;
        let old = day_of(t) - KEEP_DAYS;
        self.days.retain(|d, _| *d > old);
        true
    }

    /// (received, sent) of the days from `from` to today (Tehran)
    pub fn sum(&self, from: i64) -> (u64, u64) {
        self.days.range(from..).fold((0u64, 0u64), |a, (_, v)| {
            (a.0.saturating_add(v.0), a.1.saturating_add(v.1))
        })
    }
}

/// The counts of every server in memory (`App::traffic`): read from the database with the first sample, written back once
/// a minute
#[derive(Default)]
pub struct Memory(Mutex<Store>);

#[derive(Default)]
struct Store {
    /// None = not read yet
    m: Option<HashMap<String, Src>>,
    dirty: bool,
    /// why it was not read, as the log has it
    why: String,
}

impl Store {
    /// The counts. None: what is stored cannot be read. Nothing is counted then: written back, a list that began empty
    /// would take the place of every server's history
    fn counts(&mut self, app: &App) -> Option<&mut HashMap<String, Src>> {
        if self.m.is_none() {
            match app.db.read_json(KEY) {
                Ok(v) => self.m = Some(v.unwrap_or_default()),
                Err(e) if e != self.why => {
                    eprintln!("traffic: nothing is counted: {}", e);
                    self.why = e;
                }
                Err(_) => {}
            }
        }
        self.m.as_mut()
    }
}

fn store(app: &App) -> MutexGuard<'_, Store> {
    app.traffic.0.lock().unwrap_or_else(|e| e.into_inner())
}

/// One sample from a server: `net` is `admin::nic_sample` ({if, rx, tx, boot}; Null from an
/// older server, which is then just not counted)
pub fn note(app: &App, src: &str, net: &Value) {
    let (Some(rx), Some(tx)) = (net["rx"].as_u64(), net["tx"].as_u64()) else {
        return;
    };
    let card = net["if"].as_str().unwrap_or("");
    if card.is_empty() {
        return;
    }
    // a server that starts to leave the network's noise out counts from a new starting point (its counter is another
    // one: far below the card's own)
    let nic = &if net["clean"].as_bool() == Some(true) {
        format!("{}{}", card, CLEAN)
    } else {
        card.to_string()
    };
    let boot = net["boot"].as_str().unwrap_or("");
    let mut g = store(app);
    let Some(m) = g.counts(app) else {
        return;
    };
    let new = m
        .entry(src.to_string())
        .or_default()
        .note(nic, boot, rx, tx, now());
    g.dirty |= new;
}

/// Written to the database once a minute (a report comes every few seconds); the panel server's own
/// card is read here too
pub async fn run(app: Arc<App>) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(30));
    let mut n = 0u64;
    loop {
        tick.tick().await;
        match tokio::task::spawn_blocking(crate::admin::nic_sample).await {
            Ok(net) => note(&app, "local", &net),
            Err(e) => eprintln!("traffic: the card sample failed: {}", e),
        }
        n += 1;
        // a migration in progress owns the database: the counts stay in memory until it is over
        if n.is_multiple_of(2) && !crate::migrate::frozen() {
            save(&app);
        }
    }
}

fn save(app: &App) {
    let mut g = store(app);
    let dirty = g.dirty;
    let Some(m) = g.counts(app) else {
        return;
    };
    let t = now();
    let before = m.len();
    m.retain(|_, s| t - s.at < FORGET);
    if !dirty && m.len() == before {
        return;
    }
    let v = match serde_json::to_string(m) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("traffic: not saved: {}", e);
            return;
        }
    };
    g.dirty = false;
    drop(g);
    app.db.set(KEY, &v);
}

/// Drops the history of the servers `gone` says are no longer in the panel ("a:<agent id>", "n:<node id>"); gives
/// back what went
pub fn forget(app: &App, gone: impl Fn(&str) -> bool) -> Vec<String> {
    let out: Vec<String> = {
        let mut g = store(app);
        let Some(m) = g.counts(app) else {
            return vec![];
        };
        let l: Vec<String> = m.keys().filter(|k| gone(k)).cloned().collect();
        for k in &l {
            m.remove(k);
        }
        g.dirty |= !l.is_empty();
        l
    };
    if !out.is_empty() {
        save(app);
    }
    out
}

pub fn router() -> Router<Arc<App>> {
    Router::new().route("/api/servers/traffic", get(table))
}

/// The sources that can stand for one server of the servers list (`servers::list_json`)
fn sources_of(s: &Value) -> Vec<String> {
    let key = s["key"].as_str().unwrap_or("");
    if key == "local" {
        return vec!["local".into()];
    }
    if let Some(n) = key.strip_prefix("node:") {
        return vec![format!("n:{n}")];
    }
    let mut v = vec![format!("a:{key}")];
    if let Some(n) = s["node"]["id"]
        .as_str()
        .filter(|n| !n.is_empty() && *n != "local")
    {
        v.push(format!("n:{n}"));
    }
    v
}

/// a source heard from this recently is still reporting
const FRESH: i64 = 150;

/// Of the sources of one machine (they read the same card), one still reporting first, and of those the
/// one counting longest: an agent that went quiet must not hide the node that still reports
fn pick<'a>(m: &'a HashMap<String, Src>, srcs: &[String], t: i64) -> Option<&'a Src> {
    srcs.iter()
        .filter_map(|k| m.get(k))
        .min_by_key(|s| (t - s.at >= FRESH, s.since))
}

fn row(s: &Src, t: i64) -> Value {
    let today = day_of(t);
    let days: Vec<Value> = (0..30)
        .rev()
        .map(|i| {
            let d = today - i;
            let v = s.days.get(&d).copied().unwrap_or((0, 0));
            json!([d, v.0, v.1])
        })
        .collect();
    // the speed of the last two samples, while they are fresh
    let fresh = t - s.at < FRESH;
    json!({
        "nic": s.nic.trim_end_matches(CLEAN), "since": s.since, "at": s.at,
        "live": [if fresh { s.rrx } else { 0.0 }, if fresh { s.rtx } else { 0.0 }],
        "today": s.sum(today), "yesterday": s.days.get(&(today - 1)).copied().unwrap_or((0, 0)),
        "d7": s.sum(today - 6), "d30": s.sum(today - 29), "total": (s.trx, s.ttx), "days": days,
    })
}

async fn table(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    let list = crate::servers::list_json(&app);
    let t = now();
    let mut g = store(&app);
    let Some(m) = g.counts(&app) else {
        return crate::api::err(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "the traffic history cannot be read (see the panel's log)",
        );
    };
    let rows: Vec<Value> = list["servers"].as_array().cloned().unwrap_or_default().iter().map(|s| {
        let a = &s["agent"];
        let online = s["local"].as_bool() == Some(true) || a["online"].as_bool() == Some(true) || s["node"]["online"].as_bool() == Some(true);
        let mut r = json!({ "key": s["key"], "name": s["name"], "cc": s["cc"], "loc": s["loc"], "online": online });
        match pick(m, &sources_of(s), t) {
            Some(x) => {
                if let (Some(o), Some(v)) = (r.as_object_mut(), row(x, t).as_object()) {
                    o.extend(v.clone());
                }
            }
            // an older server that does not send its card yet
            None => r["none"] = json!(true),
        }
        r
    }).collect();
    Json(json!({ "servers": rows, "today": day_of(t), "now": t })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: u64 = 1 << 30;

    /// A history that cannot be read (a damaged value, a database that is busy) stays as it is; once it reads, the
    /// counting goes on from it
    #[test]
    fn a_history_that_cannot_be_read_is_not_written_over() {
        let app = crate::test_app();
        let net = |rx: u64| json!({ "if": "eth0", "rx": rx, "tx": 0, "boot": "b1" });
        let of = |app: &App| -> u64 {
            let kept: HashMap<String, Src> = app.db.json(KEY);
            kept["a:s1"].trx
        };
        note(&app, "a:s1", &net(G));
        note(&app, "a:s1", &net(3 * G));
        save(&app);
        let good = app.db.get(KEY);
        // the panel starts again, and the value is cut off
        let cut = &good[..good.len() - 9];
        app.db.set(KEY, cut);
        *store(&app) = Store::default();
        note(&app, "a:s1", &net(4 * G));
        assert!(forget(&app, |_| true).is_empty());
        save(&app);
        assert_eq!(app.db.get(KEY), cut);
        app.db.set(KEY, &good);
        note(&app, "a:s1", &net(5 * G));
        save(&app);
        assert_eq!(of(&app), 4 * G);
    }

    #[test]
    fn counts_the_difference_and_never_the_first_sample() {
        let mut s = Src::default();
        let t = 1_800_000_000;
        assert!(s.note("eth0", "b1", 50 * G, 70 * G, t));
        assert_eq!(
            (s.trx, s.ttx),
            (0, 0),
            "what came before the panel counted is not known"
        );
        s.note("eth0", "b1", 50 * G + 1000, 70 * G + 4000, t + 30);
        s.note("eth0", "b1", 51 * G, 71 * G, t + 60);
        assert_eq!((s.trx, s.ttx), (G, G));
        assert_eq!(s.sum(day_of(t)), (G, G));
        // the same sample again changes nothing
        assert!(!s.note("eth0", "b1", 51 * G, 71 * G, t + 90));
        assert_eq!((s.trx, s.ttx), (G, G));
    }

    #[test]
    fn a_counter_read_a_moment_apart_is_not_a_restart() {
        let mut s = Src::default();
        let t = 1_800_000_000;
        s.note("eth0#ip", "b1", 50 * G, 70 * G, t);
        // 1 MB back on the same boot: nothing happened, the total does not jump by 50 GB
        s.note("eth0#ip", "b1", 50 * G - (1 << 20), 70 * G + 5, t + 30);
        assert_eq!((s.trx, s.ttx, s.rx), (0, 5, 50 * G));
        // the clean counter follows the card's own: a new starting point, not a restart from 0
        let mut s = Src::default();
        s.note("eth0", "b1", 200 * G, 9 * G, t);
        s.note("eth0#ip", "b1", 14 * G, 9 * G, t + 30);
        assert_eq!((s.trx, s.ttx), (0, 0));
    }

    #[test]
    fn a_reboot_adds_what_came_since_boot() {
        let mut s = Src::default();
        let t = 1_800_000_000;
        s.note("eth0", "b1", 10 * G, 10 * G, t);
        s.note("eth0", "b1", 12 * G, 11 * G, t + 600);
        // rebooted: the counters start at 0, 3 GB / 1 GB moved since
        s.note("eth0", "b2", 3 * G, G, t + 1200);
        assert_eq!((s.trx, s.ttx), (5 * G, 2 * G));
        s.note("eth0", "b2", 4 * G, 2 * G, t + 1800);
        assert_eq!((s.trx, s.ttx), (6 * G, 3 * G));
        // the card came back without a reboot: from 0 again
        s.note("eth0", "b2", 1000, 2000, t + 1830);
        assert_eq!((s.trx, s.ttx), (6 * G + 1000, 3 * G + 2000));
    }

    #[test]
    fn another_card_or_an_impossible_jump_is_only_a_new_start() {
        let mut s = Src::default();
        let t = 1_800_000_000;
        s.note("eth0", "b1", 10 * G, 10 * G, t);
        s.note("ens3", "b1", 900 * G, 900 * G, t + 30);
        assert_eq!((s.trx, s.ttx), (0, 0));
        // 30 seconds, 5 TB: no card does that
        s.note("ens3", "b1", 900 * G + 5000 * G, 900 * G, t + 60);
        assert_eq!((s.trx, s.ttx), (0, 0));
        // and from there it counts again
        s.note("ens3", "b1", 900 * G + 5001 * G, 900 * G + G, t + 90);
        assert_eq!((s.trx, s.ttx), (G, G));
    }

    /// one counter going back does not reset the other: each one is counted on its own
    #[test]
    fn each_counter_is_counted_on_its_own() {
        let mut s = Src::default();
        let t = 1_800_000_000;
        s.note("eth0", "b1", 4 * G, 10 * G, t);
        // rx wrapped (a 32-bit counter) while tx moved on by 1 GB
        s.note("eth0", "b1", 1000, 11 * G, t + 30);
        assert_eq!((s.trx, s.ttx), (1000, G));
        // an impossible jump of rx alone keeps the tx bytes
        s.note("eth0", "b1", 1000 + 5000 * G, 12 * G, t + 60);
        assert_eq!((s.trx, s.ttx), (1000, 2 * G));
        // totals never wrap
        s.trx = u64::MAX - 10;
        s.note("eth0", "b1", 1000 + 5001 * G, 12 * G, t + 90);
        assert_eq!(s.trx, u64::MAX);
        s.days.insert(day_of(t) - 1, (u64::MAX, 0));
        assert_eq!(s.sum(day_of(t) - 1).0, u64::MAX);
    }

    #[test]
    fn days_are_tehran_days_and_old_ones_go() {
        let mut s = Src::default();
        // 20:29 UTC = 23:59 Tehran; 20:31 UTC = 00:01 the next day there
        let t = 1_799_965_740 - 1_799_965_740 % 86400 + 20 * 3600 + 29 * 60;
        assert_eq!(day_of(t) + 1, day_of(t + 120));
        s.note("eth0", "b1", 0, 0, t - 60);
        s.note("eth0", "b1", G, 0, t);
        s.note("eth0", "b1", 3 * G, 0, t + 120);
        assert_eq!(s.days.get(&day_of(t)).copied(), Some((G, 0)));
        assert_eq!(s.days.get(&day_of(t + 120)).copied(), Some((2 * G, 0)));
        assert_eq!(s.sum(day_of(t)), (3 * G, 0));
        // 70 days later only the new day is kept, the total stays
        s.note("eth0", "b1", 4 * G, 0, t + 70 * 86400);
        assert_eq!(s.days.len(), 1);
        assert_eq!(s.trx, 4 * G);
    }

    #[test]
    fn speed_is_bytes_a_second_of_the_last_two_samples() {
        let mut s = Src::default();
        let t = 1_800_000_000;
        s.note("eth0", "b1", 0, 0, t);
        s.note("eth0", "b1", 30_000_000, 3_000_000, t + 30);
        assert_eq!((s.rrx, s.rtx), (1_000_000.0, 100_000.0));
    }

    #[test]
    fn one_machine_with_a_node_and_an_agent_is_counted_once() {
        let mut m: HashMap<String, Src> = HashMap::new();
        let t = 1_800_000_000;
        // the agent reports the card, the node reports the same card: only one is shown
        let mut a = Src::default();
        a.note("eth0", "b1", 0, 0, t);
        a.note("eth0", "b1", 5 * G, 5 * G, t + 60);
        let mut n = Src::default();
        n.note("eth0", "b1", G, G, t + 30);
        n.note("eth0", "b1", 5 * G, 5 * G, t + 60);
        m.insert("a:s1".into(), a);
        m.insert("n:7".into(), n);
        let srv = json!({"key": "s1", "node": {"id": "7"}});
        assert_eq!(
            sources_of(&srv),
            vec!["a:s1".to_string(), "n:7".to_string()]
        );
        let p = pick(&m, &sources_of(&srv), t + 60).unwrap();
        assert_eq!(p.trx, 5 * G, "the one counting longer");
        // the agent went quiet, the node still reports: the node is shown
        m.get_mut("n:7")
            .unwrap()
            .note("eth0", "b1", 6 * G, 6 * G, t + 600);
        let p = pick(&m, &sources_of(&srv), t + 610).unwrap();
        assert_eq!(p.trx, 5 * G, "the source still reporting");
        assert_eq!(p.at, t + 600);
        assert_eq!(
            sources_of(&json!({"key": "local"})),
            vec!["local".to_string()]
        );
        assert_eq!(
            sources_of(&json!({"key": "node:9"})),
            vec!["n:9".to_string()]
        );
    }
}
