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
/// Moved less than this: an app's ping (one page or two), no device
const PING: i64 = 16_384;
/// A connection that was in use for less than this, moved less than `BRIEF_BYTES` and has been quiet for `BRIEF_QUIET` was a
/// ping too: the app is gone, and QUIC keeps the connection open for up to a minute without it
const BRIEF: i64 = 5;
const BRIEF_BYTES: i64 = 65_536;
const BRIEF_QUIET: i64 = 30;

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
    /// the password it logged in with, as the panel names it (None: not known)
    pass: Option<String>,
}

impl Device {
    fn total(&self) -> i64 {
        self.bytes.0.saturating_add(self.bytes.1)
    }

    /// Somebody is there: it is open, and not just what an app's ping left open
    fn in_use(&self, t: i64) -> bool {
        let moved = self.total() - self.base;
        let brief = moved < BRIEF_BYTES && self.last - self.first < BRIEF;
        self.open && moved >= PING && !(brief && t - self.last >= BRIEF_QUIET)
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
    /// user → a password that was good when this program started: what is open and did not log in here came with it
    first: Option<HashMap<String, String>>,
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
            if d.in_use(t) {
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

    /// `was` = password → user as it was before a sync. What was open when this program started came with a password of
    /// the first one.
    fn started_with(&mut self, was: &HashMap<String, String>) {
        let first = self.first.get_or_insert_with(|| {
            let mut m = HashMap::new();
            m.extend(was.iter().map(|(pass, user)| (user.clone(), pass.clone())));
            m
        });
        for (id, d) in self.devices.iter_mut() {
            if d.open && d.pass.is_none() {
                d.pass = first.get(owner(id)).cloned();
            }
        }
    }

    /// The open ids to end: the password they came with is not (or not any more) one of a user here (`users`: password →
    /// user), and the ones in `out`. An account that got a new link keeps its name, but whoever has the old one goes.
    fn to_end(&self, users: &HashMap<String, String>, out: &HashSet<String>) -> Vec<String> {
        let names: HashSet<&str> = users.values().map(String::as_str).collect();
        let may = |id: &str, d: &Device| match &d.pass {
            Some(p) => users.get(p).is_some_and(|u| u == owner(id)),
            None => names.contains(owner(id)),
        };
        self.devices
            .iter()
            .filter(|(id, d)| d.open && (!may(id, d) || out.contains(*id)))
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
        d.pass = None;
        Some(id)
    }

    /// The password the login of `id` had
    fn came_with(&mut self, id: &str, pass: String) {
        self.devices.entry(id.to_string()).or_default().pass = Some(pass);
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

/// One sync round: `users` (password → user) may be here, `was` is that list before this sync, `cap` and `out` are the
/// panel's word on their devices. Ends whoever may not.
pub async fn sync(
    app: &App,
    was: &HashMap<String, String>,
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
    // (before anything can go wrong: the next round's `was` is this round's list)
    meter().started_with(was);
    if let Err(e) = read(app).await {
        eprintln!("hysteria2: {}", e);
        return Report::default();
    }
    let (end, report) = {
        let mut m = meter();
        if m.run.is_empty() {
            return Report::default();
        }
        m.started_with(was);
        let logins = m.logins(now());
        let end = m.to_end(users, &out);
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

/// A login of `user` with the right password (`pass`, as the panel names it): the id it goes on with, None = no place is
/// free
pub async fn login(app: &App, user: &str, pass: String) -> Option<String> {
    let allowed = allowed().clone();
    let (port, secret) = api(app);
    let id = door()
        .login(user, &allowed, || crate::hy2::online(&port, &secret))
        .await?;
    meter().came_with(&id, pass);
    Some(id)
}

#[cfg(test)]
#[path = "hy2meter_tests.rs"]
mod tests;
