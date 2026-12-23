//! Hysteria2's users on this server: who is logged in, what they moved, who may log in.
//!
//! Hysteria counts, lists and ends connections by the id its login check answered with. Until 4.2 that was the user's
//! name for every device: ending one ended whichever moved data first, an order to end somebody who was not there waited
//! for their next login and cut that one, and a phone that changed its network was refused for half a minute because its
//! dead connection still held the name. 4.3: every login has an id of its own (`ali`, `ali~1`, `ali~2` …).
//!
//! The counters are read, never reset: what the panel did not hear is in the next answer.
use crate::counted::Counted;
use crate::util::now;
use crate::App;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const SERVICE: &str = "hysteria-server.service";
/// Between the user's name and the number of the login (no account name has it, see `util::valid_cfg_name`)
const SEP: char = '~';
/// The most logins of one user open at the same time
const MAX_LOGINS: usize = 64;
/// How often the counters are read between the panel's rounds
const EVERY: Duration = Duration::from_secs(5);
/// Hysteria lists a login only after it answered it
const LISTED_AFTER: Duration = Duration::from_secs(3);
/// A connection that moved nothing for this long holds no place against a new login: a phone that changed its network, or
/// an app's ping
const QUIET: i64 = 10;
/// Moved less than this: an app's ping, no device
const PING: i64 = 1024;

/// The user a login id belongs to
fn owner(id: &str) -> &str {
    id.split_once(SEP).map_or(id, |x| x.0)
}

fn number(id: &str) -> &str {
    id.split_once(SEP).map_or("0", |x| x.1)
}

fn login_id(user: &str, n: &str) -> String {
    if n == "0" {
        user.to_string()
    } else {
        format!("{}{}{}", user, SEP, n)
    }
}

/// An open login that is a device, as the panel gets it
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Login {
    pub no: String,
    /// seconds since it logged in, and since it last moved data
    pub age: i64,
    pub idle: i64,
}

/// One login id since Hysteria started
#[derive(Clone, Debug, Default)]
struct Device {
    /// (received, sent) by Hysteria's count
    bytes: (i64, i64),
    /// what it had moved when it last logged in
    base: i64,
    first: i64,
    last: i64,
    open: bool,
}

impl Device {
    fn total(&self) -> i64 {
        self.bytes.0.saturating_add(self.bytes.1)
    }
}

#[derive(Default)]
struct Meter {
    /// the running Hysteria (`sys::service_run`)
    run: String,
    devices: HashMap<String, Device>,
    /// the last counters of the process before
    before: Option<Counted>,
    /// what a panel from before 4.3 was told (it wants what moved since its last question)
    told: HashMap<String, (i64, i64)>,
    /// ids that were ended while this Hysteria runs: Hysteria may still hold the order, the next login with that id would
    /// be cut
    ended: HashSet<String>,
    /// ids given a moment ago
    given: HashMap<String, Instant>,
}

/// Bytes by login id: (received, sent)
pub type Traffic = HashMap<String, (i64, i64)>;
/// Open connections by login id
pub type Open = HashMap<String, i64>;

impl Meter {
    /// A new reading of process `run`
    fn take(&mut self, run: &str, traffic: &Traffic, open: &Open, t: i64) {
        if self.run != run {
            // what this program finds when it starts was told by the one before it
            let known = !self.run.is_empty();
            if known {
                self.before = Some(self.counted());
            }
            self.run = run.to_string();
            self.devices.clear();
            self.ended.clear();
            self.told.clear();
            if !known {
                for (id, b) in traffic {
                    let e = self.told.entry(owner(id).to_string()).or_default();
                    *e = (e.0.saturating_add(b.0), e.1.saturating_add(b.1));
                }
            }
        }
        for (id, b) in traffic {
            let d = self.devices.entry(id.clone()).or_default();
            if b.0.saturating_add(b.1) > d.total() {
                d.last = t;
            }
            d.bytes = *b;
        }
        for id in open.keys() {
            self.devices.entry(id.clone()).or_default();
        }
        for (id, d) in self.devices.iter_mut() {
            let is = open.get(id).is_some_and(|c| *c > 0);
            if is && !d.open {
                d.first = t;
            }
            d.open = is;
        }
    }

    /// The counters by user
    fn counted(&self) -> Counted {
        let mut users: BTreeMap<String, i64> = BTreeMap::new();
        for (id, d) in &self.devices {
            let e = users.entry(owner(id).to_string()).or_default();
            *e = e.saturating_add(d.total());
        }
        Counted {
            run: self.run.clone(),
            users,
        }
    }

    /// What moved since the last question, for a panel from before 4.3
    fn news(&mut self) -> Traffic {
        let mut now = Traffic::new();
        for (id, d) in &self.devices {
            let e = now.entry(owner(id).to_string()).or_default();
            *e = (e.0.saturating_add(d.bytes.0), e.1.saturating_add(d.bytes.1));
        }
        let new = now
            .iter()
            .filter_map(|(u, b)| {
                let was = self.told.get(u).copied().unwrap_or_default();
                let d = ((b.0 - was.0).max(0), (b.1 - was.1).max(0));
                (d != (0, 0)).then(|| (u.clone(), d))
            })
            .collect();
        self.told = now;
        new
    }

    /// The open logins of every user that are devices
    fn logins(&self, t: i64) -> HashMap<String, Vec<Login>> {
        let mut m: HashMap<String, Vec<Login>> = HashMap::new();
        for (id, d) in &self.devices {
            if d.open && d.total() - d.base >= PING {
                m.entry(owner(id).to_string()).or_default().push(Login {
                    no: number(id).to_string(),
                    age: (t - d.first).max(0),
                    idle: (t - d.last).max(0),
                });
            }
        }
        for v in m.values_mut() {
            v.sort_by(|a, b| b.age.cmp(&a.age).then(a.no.cmp(&b.no)));
        }
        m
    }

    /// The open ids to end: of users that may not be here, and the ones in `out`
    fn to_end(&self, users: &HashSet<&str>, out: &HashSet<String>) -> Vec<String> {
        self.devices
            .iter()
            .filter(|(id, d)| d.open && (!users.contains(owner(id)) || out.contains(*id)))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// The id a new login of `user` goes on with (None = no place). `cap` = how many devices the panel allows here now
    /// (None: it has not said, whoever has the password may come); `out` = ids without a place.
    fn let_in(
        &mut self,
        user: &str,
        open: &Open,
        cap: Option<i64>,
        out: &HashSet<String>,
        at: Instant,
        t: i64,
    ) -> Option<String> {
        self.given
            .retain(|_, g| at.saturating_duration_since(*g) < LISTED_AFTER);
        let taken =
            |id: &String| open.get(id).is_some_and(|c| *c > 0) || self.given.contains_key(id);
        let ids: Vec<String> = (0..MAX_LOGINS)
            .map(|n| login_id(user, &n.to_string()))
            .collect();
        if let Some(cap) = cap {
            let busy = ids
                .iter()
                .filter(|id| taken(id) && !out.contains(*id))
                .filter(|id| {
                    self.given.contains_key(*id)
                        || self.devices.get(*id).is_some_and(|d| t - d.last < QUIET)
                })
                .count();
            if busy as i64 >= cap {
                return None;
            }
        }
        let free: Vec<&String> = ids
            .iter()
            .filter(|id| !taken(id) && !out.contains(*id))
            .collect();
        let id = free
            .iter()
            .find(|id| !self.ended.contains(**id))
            .or(free.first())
            .map(|id| id.to_string())?;
        self.given.insert(id.clone(), at);
        let d = self.devices.entry(id.clone()).or_default();
        d.base = d.total();
        d.first = t;
        Some(id)
    }
}

fn meter() -> std::sync::MutexGuard<'static, Meter> {
    static M: std::sync::OnceLock<Mutex<Meter>> = std::sync::OnceLock::new();
    M.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// What the panel allows here (set with every sync)
#[derive(Clone, Default)]
struct Allowed {
    /// user → devices, for accounts that have more of them than places
    cap: HashMap<String, i64>,
    /// login ids without a place
    out: HashSet<String>,
}

fn allowed() -> std::sync::MutexGuard<'static, Allowed> {
    static A: std::sync::OnceLock<Mutex<Allowed>> = std::sync::OnceLock::new();
    A.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Where Hysteria's own API is on this server, and its key ("" = no Hysteria2 here)
fn api(app: &App) -> (String, String) {
    let g = |k: &str| app.env.get(k).cloned().unwrap_or_default();
    (g("HY2_STATS_PORT"), g("HY2_SECRET"))
}

/// Reads Hysteria's counters and its open connections once. An error says what could not be read (nothing is taken over
/// then: the next reading has it all).
async fn read(app: &App) -> Result<(), String> {
    let (port, secret) = api(app);
    if port.is_empty() {
        return Ok(());
    }
    let run = crate::sys::service_run(SERVICE);
    if run.is_empty() {
        return Ok(());
    }
    let traffic = crate::hy2::traffic(&port, &secret).await?;
    let open = crate::hy2::online(&port, &secret).await?;
    // restarted while it was read: whose counters these are is not known
    if crate::sys::service_run(SERVICE) == run {
        meter().take(&run, &traffic, &open, now());
    }
    Ok(())
}

/// Reads the counters every few seconds, so a restart of Hysteria loses no more than that, and how quiet a connection is
/// is known when somebody logs in
pub fn start(app: Arc<App>) {
    if api(&app).0.is_empty() {
        return;
    }
    tokio::spawn(async move {
        let mut last = String::new();
        loop {
            let e = read(&app).await.err().unwrap_or_default();
            if e != last && !e.is_empty() {
                eprintln!("hysteria2: {}", e);
            }
            last = e;
            tokio::time::sleep(EVERY).await;
        }
    });
}

/// What one sync brings back to the panel
#[derive(Default)]
pub struct Report {
    pub now: Option<Counted>,
    pub before: Option<Counted>,
    pub logins: Option<HashMap<String, Vec<Login>>>,
    /// for a panel from before 4.3: what moved since its last question, and the devices of every user
    pub news: Traffic,
    pub online: Open,
}

/// One sync round: `users` may be here, `cap` and `out` are the panel's word on their devices. Ends whoever may not.
pub async fn sync(
    app: &App,
    users: &HashMap<String, String>,
    cap: HashMap<String, i64>,
    out: &HashMap<String, Vec<String>>,
) -> Report {
    let out: HashSet<String> = out
        .iter()
        .flat_map(|(u, nos)| nos.iter().map(|n| login_id(u, n)))
        .collect();
    *allowed() = Allowed {
        cap,
        out: out.clone(),
    };
    if let Err(e) = read(app).await {
        eprintln!("hysteria2: {}", e);
        return Report::default();
    }
    let (end, report) = {
        let mut m = meter();
        if m.run.is_empty() {
            return Report::default();
        }
        let names: HashSet<&str> = users.values().map(String::as_str).collect();
        let logins = m.logins(now());
        let end = m.to_end(&names, &out);
        m.ended.extend(end.iter().cloned());
        let report = Report {
            now: Some(m.counted()),
            before: m.before.clone(),
            news: m.news(),
            online: logins
                .iter()
                .map(|(u, v)| {
                    let busy = v.iter().filter(|l| l.idle < 35).count().max(1);
                    (u.clone(), busy as i64)
                })
                .collect(),
            logins: Some(logins),
        };
        (end, report)
    };
    let (port, secret) = api(app);
    crate::hy2::end(&port, &secret, &end).await;
    report
}

/// One login at a time per user: what is open and what is given go together
fn login_lock(user: &str) -> Arc<tokio::sync::Mutex<()>> {
    static L: std::sync::OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
        std::sync::OnceLock::new();
    let mut m = L
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // 3.85: a lock nobody holds or waits on is dropped (the map held every name that ever logged in)
    if m.len() >= 256 {
        m.retain(|_, l| Arc::strong_count(l) > 1);
    }
    m.entry(user.to_string()).or_default().clone()
}

/// A login of `user` with the right password: the id it goes on with, None = no place is free
pub async fn login(app: &App, user: &str) -> Option<String> {
    let lock = login_lock(user);
    let _one = lock.lock().await;
    let Allowed { cap, out } = allowed().clone();
    let (port, secret) = api(app);
    // without the list a new login could get the id of one that is open; Hysteria itself asks here, so its API answers
    let open = match crate::hy2::online(&port, &secret).await {
        Ok(o) => o,
        Err(e) => {
            eprintln!("hysteria2: a login of {} was refused: {}", user, e);
            return None;
        }
    };
    meter().let_in(
        user,
        &open,
        cap.get(user).copied(),
        &out,
        Instant::now(),
        now(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn traffic(v: &[(&str, i64)]) -> Traffic {
        v.iter().map(|(k, b)| (k.to_string(), (0, *b))).collect()
    }
    fn open(v: &[&str]) -> Open {
        v.iter().map(|k| (k.to_string(), 1)).collect()
    }
    fn ids(v: &[&str]) -> HashSet<String> {
        v.iter().map(|k| k.to_string()).collect()
    }

    #[test]
    fn every_login_has_an_id_of_its_own() {
        let mut m = Meter::default();
        let none = HashSet::new();
        let t0 = Instant::now();
        let mut login = |o: &[&str], t| m.let_in("ali", &open(o), None, &none, t0, t);
        assert_eq!(login(&[], 100).as_deref(), Some("ali"));
        // Hysteria does not list the first one yet: another device at the same moment is another login
        assert_eq!(login(&[], 100).as_deref(), Some("ali~1"));
        assert_eq!(login(&["ali", "ali~1"], 101).as_deref(), Some("ali~2"));
        assert_eq!((owner("ali~2"), number("ali~2")), ("ali", "2"));
        assert_eq!((owner("ali"), number("ali")), ("ali", "0"));
        assert_eq!(login_id("ali", number("ali~7")), "ali~7");
        // never without an end
        let all: Vec<String> = (0..MAX_LOGINS)
            .map(|n| login_id("ali", &n.to_string()))
            .collect();
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        assert_eq!(login(&all, 102), None);
        // reconnecting at once is no problem (it was one: refused for 3 seconds)
        let mut m = Meter::default();
        for t in 0..5 {
            assert!(m
                .let_in("sara", &open(&[]), Some(1), &none, t0 + LISTED_AFTER * t, 0)
                .is_some());
        }
    }

    #[test]
    fn a_dead_connection_holds_no_place_and_a_used_one_does() {
        let mut m = Meter::default();
        let none = HashSet::new();
        let t0 = Instant::now();
        m.take("p1", &traffic(&[]), &open(&[]), 100);
        m.let_in("ali", &open(&[]), Some(1), &none, t0, 100);
        m.take("p1", &traffic(&[("ali", 90_000)]), &open(&["ali"]), 105);
        let later = t0 + LISTED_AFTER;
        // the phone is in use: a second device has no place
        let o = open(&["ali"]);
        assert_eq!(m.let_in("ali", &o, Some(1), &none, later, 108), None);
        // … unless the panel knows of no such limit (it closes the second one when both stay)
        assert!(m.let_in("ali", &o, None, &none, later, 108).is_some());
        // it left the Wi-Fi: its old connection is open for half a minute more, but nothing moves on it
        let mut m = Meter::default();
        m.take("p1", &traffic(&[("ali", 90_000)]), &o, 105);
        m.take("p1", &traffic(&[("ali", 90_000)]), &o, 110);
        assert_eq!(
            m.let_in("ali", &o, Some(1), &none, later, 116).as_deref(),
            Some("ali~1")
        );
    }

    #[test]
    fn an_ended_login_leaves_its_id_and_nobody_is_ended_who_is_not_there() {
        let mut m = Meter::default();
        let none = HashSet::new();
        let t0 = Instant::now();
        m.take(
            "p1",
            &traffic(&[("ali", 9_000), ("ali~1", 9_000), ("sara", 5), ("reza", 5)]),
            &open(&["ali", "ali~1", "reza"]),
            100,
        );
        // sara may not be here any more but is not connected: an order to end her would cut her next login
        let users: HashSet<&str> = ["ali"].into();
        let mut end = m.to_end(&users, &ids(&["ali~1"]));
        end.sort();
        assert_eq!(end, ["ali~1", "reza"]);
        m.ended.extend(end);
        let id = m.let_in("ali", &open(&["ali"]), None, &none, t0, 101);
        assert_eq!(id.as_deref(), Some("ali~2"), "the ended id waits");
        let id = m.let_in("reza", &open(&[]), None, &none, t0, 101);
        assert_eq!(id.as_deref(), Some("reza~1"));
        // an id the panel has no place for is never given
        let out = ids(&["ali~3"]);
        let id = m.let_in("ali", &open(&["ali"]), None, &out, t0, 101);
        assert_eq!(id.as_deref(), Some("ali~4"));
        // Hysteria restarted: it holds no old orders
        m.take("p2", &traffic(&[]), &open(&[]), 110);
        let id = m.let_in("reza", &open(&[]), None, &none, t0 + LISTED_AFTER, 111);
        assert_eq!(id.as_deref(), Some("reza"));
    }

    #[test]
    fn the_counters_survive_lost_answers_and_restarts() {
        let mut m = Meter::default();
        m.take(
            "p1",
            &traffic(&[("ali", 100), ("ali~1", 50)]),
            &open(&["ali"]),
            100,
        );
        let c = m.counted();
        assert_eq!(
            (c.run.as_str(), c.users["ali"], &m.before),
            ("p1", 150, &None)
        );
        // the first reading of this program was already told by the one before it (to a panel that wants news only)
        assert!(m.news().is_empty());
        m.take(
            "p1",
            &traffic(&[("ali", 170), ("ali~1", 50)]),
            &open(&["ali"]),
            105,
        );
        assert_eq!(m.news(), HashMap::from([("ali".to_string(), (0, 70))]));
        assert!(m.news().is_empty());
        m.take("p2", &traffic(&[("ali", 7)]), &open(&["ali"]), 110);
        let b = m.before.clone().unwrap();
        assert_eq!((b.run.as_str(), b.users["ali"]), ("p1", 220));
        assert_eq!(m.news(), HashMap::from([("ali".to_string(), (0, 7))]));
        assert_eq!(m.counted().users["ali"], 7);
    }

    #[test]
    fn an_apps_ping_is_no_device() {
        let mut m = Meter::default();
        let none = HashSet::new();
        m.take("p1", &traffic(&[("ali", 80_000)]), &open(&[]), 100);
        let id = m.let_in("ali", &open(&[]), None, &none, Instant::now(), 101);
        assert_eq!(id.as_deref(), Some("ali"));
        m.take("p1", &traffic(&[("ali", 80_300)]), &open(&["ali"]), 105);
        assert!(m.logins(105).is_empty(), "300 bytes since it logged in");
        m.take("p1", &traffic(&[("ali", 99_000)]), &open(&["ali"]), 110);
        let l = |age, idle| Login {
            no: "0".into(),
            age,
            idle,
        };
        assert_eq!(m.logins(110)["ali"], vec![l(5, 0)]);
        m.take("p1", &traffic(&[("ali", 99_000)]), &open(&["ali"]), 140);
        assert_eq!(m.logins(140)["ali"], vec![l(35, 30)]);
    }
}
