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
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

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
/// How old the list of open logins may be that a new login is checked against: when hundreds of phones come back at once
/// (a tunnel that fell over to another) they share one question to Hysteria
const FRESH: Duration = Duration::from_secs(1);
/// … and while Hysteria does not answer: its API being slow for a moment turns nobody away
const STALE: Duration = Duration::from_secs(30);
/// How long a login waits for a new list when there is one that will do
const PATIENCE: Duration = Duration::from_secs(1);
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
    /// ids given so lately that `open` may not name them yet
    given: HashMap<String, Instant>,
    /// Hysteria's list of open logins, and when it was asked for it (None: it never answered)
    open: Open,
    asked: Option<Instant>,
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

    /// The answer to a question of `asked` about the open logins (an answer that was overtaken by a newer one says nothing
    /// new). An id given shortly before the question may be missing in it: it stays noted until a list must have it.
    fn heard(&mut self, asked: Instant, open: Open) {
        if self.asked.is_some_and(|a| a > asked) {
            return;
        }
        self.given
            .retain(|_, g| asked.saturating_duration_since(*g) < LISTED_AFTER);
        self.open = open;
        self.asked = Some(asked);
    }

    /// The id a new login of `user` goes on with (None = no place). `cap` = how many devices the panel allows here now
    /// (None: it has not said, whoever has the password may come); `out` = ids without a place.
    fn let_in(
        &mut self,
        user: &str,
        cap: Option<i64>,
        out: &HashSet<String>,
        at: Instant,
        t: i64,
    ) -> Option<String> {
        let taken =
            |id: &String| self.open.get(id).is_some_and(|c| *c > 0) || self.given.contains_key(id);
        let lately = |id: &String| {
            self.given
                .get(id)
                .is_some_and(|g| at.saturating_duration_since(*g) < LISTED_AFTER)
        };
        let ids: Vec<String> = (0..MAX_LOGINS)
            .map(|n| login_id(user, &n.to_string()))
            .collect();
        if let Some(cap) = cap {
            let busy = ids
                .iter()
                .filter(|id| taken(id) && !out.contains(*id))
                .filter(|id| {
                    lately(id) || self.devices.get(*id).is_some_and(|d| t - d.last < QUIET)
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

/// Where the logins of this server come in
#[derive(Default)]
struct Door {
    meter: Mutex<Meter>,
    /// one asks Hysteria for its list, the others wait for that answer; when it last gave none
    asking: tokio::sync::Mutex<Option<Instant>>,
}

impl Door {
    fn meter(&self) -> std::sync::MutexGuard<'_, Meter> {
        self.meter.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A list asked for at `since` or later, or the last one while Hysteria gives none (`STALE`). An error: there is no list
    /// to go by.
    async fn list<F>(&self, since: Instant, ask: impl Fn() -> F) -> Result<(), String>
    where
        F: Future<Output = Result<Open, String>>,
    {
        let has = |from: Option<Instant>| self.meter().asked.is_some_and(|a| Some(a) >= from);
        if has(Some(since)) {
            return Ok(());
        }
        let mut failed = self.asking.lock().await;
        // somebody else may have asked while this one waited
        if has(Some(since)) {
            return Ok(());
        }
        let at = Instant::now();
        let will_do = has(at.checked_sub(STALE));
        if failed.is_some_and(|f| at.saturating_duration_since(f) < FRESH) {
            return will_do
                .then_some(())
                .ok_or_else(|| "it gave no list a moment ago".into());
        }
        let answer = if will_do {
            tokio::time::timeout(PATIENCE, ask())
                .await
                .unwrap_or_else(|_| Err("its API (/online): no answer yet".into()))
        } else {
            ask().await
        };
        match answer {
            Ok(open) => {
                *failed = None;
                self.meter().heard(at, open);
                Ok(())
            }
            Err(e) => {
                *failed = Some(Instant::now());
                if will_do {
                    eprintln!("hysteria2: {} (logins go by its last list)", e);
                    return Ok(());
                }
                Err(e)
            }
        }
    }

    /// A login of `user`: the id it goes on with, None = no place is free
    async fn login<F>(&self, user: &str, allowed: &Allowed, ask: impl Fn() -> F) -> Option<String>
    where
        F: Future<Output = Result<Open, String>>,
    {
        let came = Instant::now();
        // nobody is told that every place is taken by a list from before they came: the old connection of the same phone may
        // have ended since
        for since in [came.checked_sub(FRESH).unwrap_or(came), came] {
            // without a list a new login could get the id of one that is open
            if let Err(e) = self.list(since, &ask).await {
                eprintln!("hysteria2: a login of {} was refused: {}", user, e);
                return None;
            }
            let id = self.meter().let_in(
                user,
                allowed.cap.get(user).copied(),
                &allowed.out,
                Instant::now(),
                now(),
            );
            if id.is_some() {
                return id;
            }
        }
        None
    }
}

fn door() -> &'static Door {
    static D: std::sync::OnceLock<Door> = std::sync::OnceLock::new();
    D.get_or_init(Default::default)
}

fn meter() -> std::sync::MutexGuard<'static, Meter> {
    door().meter()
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
    let asked = Instant::now();
    let open = crate::hy2::online(&port, &secret).await?;
    // restarted while it was read: whose counters these are is not known
    if crate::sys::service_run(SERVICE) == run {
        let mut m = meter();
        m.take(&run, &traffic, &open, now());
        m.heard(asked, open);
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

/// A login of `user` with the right password: the id it goes on with, None = no place is free
pub async fn login(app: &App, user: &str) -> Option<String> {
    let allowed = allowed().clone();
    let (port, secret) = api(app);
    door()
        .login(user, &allowed, || crate::hy2::online(&port, &secret))
        .await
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
    /// A login at the moment Hysteria listed `open`
    fn let_in(
        m: &mut Meter,
        user: &str,
        open: Open,
        cap: Option<i64>,
        out: &HashSet<String>,
        at: Instant,
        t: i64,
    ) -> Option<String> {
        m.heard(at, open);
        m.let_in(user, cap, out, at, t)
    }

    #[test]
    fn every_login_has_an_id_of_its_own() {
        let mut m = Meter::default();
        let none = HashSet::new();
        let t0 = Instant::now();
        let mut login = |o: &[&str], t| let_in(&mut m, "ali", open(o), None, &none, t0, t);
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
            let at = t0 + LISTED_AFTER * t;
            assert!(let_in(&mut m, "sara", open(&[]), Some(1), &none, at, 0).is_some());
        }
    }

    #[test]
    fn a_dead_connection_holds_no_place_and_a_used_one_does() {
        let mut m = Meter::default();
        let none = HashSet::new();
        let t0 = Instant::now();
        m.take("p1", &traffic(&[]), &open(&[]), 100);
        let_in(&mut m, "ali", open(&[]), Some(1), &none, t0, 100);
        m.take("p1", &traffic(&[("ali", 90_000)]), &open(&["ali"]), 105);
        let later = t0 + LISTED_AFTER;
        // the phone is in use: a second device has no place
        let o = open(&["ali"]);
        assert_eq!(
            let_in(&mut m, "ali", o.clone(), Some(1), &none, later, 108),
            None
        );
        // … unless the panel knows of no such limit (it closes the second one when both stay)
        assert!(let_in(&mut m, "ali", o.clone(), None, &none, later, 108).is_some());
        // it left the Wi-Fi: its old connection is open for half a minute more, but nothing moves on it
        let mut m = Meter::default();
        m.take("p1", &traffic(&[("ali", 90_000)]), &o, 105);
        m.take("p1", &traffic(&[("ali", 90_000)]), &o, 110);
        assert_eq!(
            let_in(&mut m, "ali", o.clone(), Some(1), &none, later, 116).as_deref(),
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
        let id = let_in(&mut m, "ali", open(&["ali"]), None, &none, t0, 101);
        assert_eq!(id.as_deref(), Some("ali~2"), "the ended id waits");
        let id = let_in(&mut m, "reza", open(&[]), None, &none, t0, 101);
        assert_eq!(id.as_deref(), Some("reza~1"));
        // an id the panel has no place for is never given
        let out = ids(&["ali~3"]);
        let id = let_in(&mut m, "ali", open(&["ali"]), None, &out, t0, 101);
        assert_eq!(id.as_deref(), Some("ali~4"));
        // Hysteria restarted: it holds no old orders
        m.take("p2", &traffic(&[]), &open(&[]), 110);
        let id = let_in(
            &mut m,
            "reza",
            open(&[]),
            None,
            &none,
            t0 + LISTED_AFTER,
            111,
        );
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
        let id = let_in(&mut m, "ali", open(&[]), None, &none, Instant::now(), 101);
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

    fn allow(cap: &[(&str, i64)]) -> Allowed {
        Allowed {
            cap: cap.iter().map(|(u, n)| (u.to_string(), *n)).collect(),
            out: HashSet::new(),
        }
    }

    /// Hysteria as the tests answer for it: how often it was asked, and what it says
    #[derive(Default)]
    struct Hysteria {
        asked: std::cell::Cell<usize>,
        says: std::cell::RefCell<Option<Result<Open, String>>>,
        /// how long it takes
        slow: std::cell::Cell<Duration>,
    }

    impl Hysteria {
        fn new(says: Result<Open, String>) -> Hysteria {
            let h = Hysteria::default();
            h.now(says);
            h
        }
        fn now(&self, says: Result<Open, String>) {
            *self.says.borrow_mut() = Some(says);
        }
        async fn ask(&self) -> Result<Open, String> {
            self.asked.set(self.asked.get() + 1);
            tokio::time::sleep(self.slow.get()).await;
            self.says.borrow().clone().unwrap()
        }
    }

    async fn wait(ms: u64) {
        tokio::time::advance(Duration::from_millis(ms)).await;
    }

    /// Every phone of a tunnel that fell over comes back at once: one question to Hysteria, and no two logins (also of one
    /// user) get the same id
    #[tokio::test(start_paused = true)]
    async fn a_storm_of_logins_asks_hysteria_once() {
        let (d, all) = (Door::default(), allow(&[]));
        let h = Hysteria::new(Ok(open(&["u1", "u2~1"])));
        h.slow.set(Duration::from_millis(40));
        let users: Vec<String> = (0..300).map(|i| format!("u{}", i % 100)).collect();
        let got =
            futures_util::future::join_all(users.iter().map(|u| d.login(u, &all, || h.ask())))
                .await;
        assert_eq!(h.asked.get(), 1);
        let given: Vec<String> = got.into_iter().flatten().collect();
        assert_eq!(given.len(), 300, "everyone is in");
        let one: HashSet<&String> = given.iter().collect();
        assert_eq!(one.len(), 300, "an id was given twice");
        assert!(!one.contains(&"u1".to_string()) && !one.contains(&"u2~1".to_string()));
        // a second later it is asked again
        wait(1_100).await;
        assert!(d.login("sara", &all, || h.ask()).await.is_some());
        assert_eq!(h.asked.get(), 2);
    }

    /// Hysteria's API fails or hangs for a moment: the last list does, together with what was given since, however long ago
    /// that was; and it is not asked over and over
    #[tokio::test(start_paused = true)]
    async fn a_moment_without_the_list_turns_nobody_away() {
        let (d, all) = (Door::default(), allow(&[]));
        let h = Hysteria::new(Ok(open(&["ali"])));
        let id = d.login("ali", &all, || h.ask()).await;
        assert_eq!(id.as_deref(), Some("ali~1"));
        h.now(Err("its API (/online) answered 500".into()));
        wait(10_000).await;
        // (`ali~1` is open since, the old list does not know it)
        let id = d.login("ali", &all, || h.ask()).await;
        assert_eq!(id.as_deref(), Some("ali~2"));
        assert_eq!(h.asked.get(), 2);
        assert!(d.login("sara", &all, || h.ask()).await.is_some());
        assert_eq!(h.asked.get(), 2, "it failed a moment ago");
        // it takes the question and says nothing
        h.slow.set(Duration::from_secs(3_600));
        wait(5_000).await;
        let t = Instant::now();
        assert!(d.login("reza", &all, || h.ask()).await.is_some());
        assert!(t.elapsed() <= PATIENCE + Duration::from_millis(5));
        // a list that is too old says nothing about who is here
        h.slow.set(Duration::ZERO);
        wait(STALE.as_millis() as u64).await;
        assert_eq!(d.login("nima", &all, || h.ask()).await, None);
        // it is back: what the lists between did not show is known again
        h.now(Ok(open(&["ali", "ali~1", "ali~2"])));
        wait(1_100).await;
        let id = d.login("ali", &all, || h.ask()).await;
        assert_eq!(id.as_deref(), Some("ali~3"));
    }

    /// Without any list nobody gets an id that may be taken, and a crowd does not wait one after another for the same answer
    #[tokio::test(start_paused = true)]
    async fn without_any_list_a_crowd_is_refused_together() {
        let (d, all) = (Door::default(), allow(&[]));
        let h = Hysteria::new(Err("its API (/online): refused".into()));
        h.slow.set(Duration::from_secs(5));
        let t = Instant::now();
        let got =
            futures_util::future::join_all((0..50).map(|_| d.login("ali", &all, || h.ask()))).await;
        assert!(got.iter().all(Option::is_none));
        assert_eq!(h.asked.get(), 1);
        assert!(t.elapsed() < Duration::from_secs(6));
    }

    /// The limit goes by what is true when the login comes: a list from before is asked for again before a phone is told that
    /// its own old connection holds its place
    #[tokio::test(start_paused = true)]
    async fn a_place_that_was_just_left_is_free() {
        let (d, one) = (Door::default(), allow(&[("ali", 1)]));
        let h = Hysteria::new(Ok(open(&["ali"])));
        let t = now();
        d.meter()
            .take("p1", &traffic(&[("ali", 90_000)]), &open(&["ali"]), t);
        // its device is in use: no place, and that was asked anew
        assert_eq!(d.login("ali", &one, || h.ask()).await, None);
        wait(500).await;
        assert_eq!(d.login("ali", &one, || h.ask()).await, None);
        assert_eq!(h.asked.get(), 2);
        h.now(Ok(open(&[])));
        wait(100).await;
        let id = d.login("ali", &one, || h.ask()).await;
        assert_eq!(id.as_deref(), Some("ali"));
        // an answer that was overtaken does not bring back what a newer one ended
        let old = Instant::now() - Duration::from_secs(20);
        d.meter().heard(old, open(&["ali", "ali~1"]));
        assert!(d.meter().open.is_empty());
    }
}
