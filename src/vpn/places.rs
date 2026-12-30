//! The places of an account: how many devices may use it at the same time, over every server, protocol and app.
//!
//! 4.3: nothing is closed beforehand. Until 4.2 an account with as many devices as places was taken off every other
//! server and protocol at once, so whoever changed the protocol, the server or the network waited one to two and a half
//! minutes for a place held by a connection that was already gone, and every connect of a one-device account changed
//! every server. Now an account is open everywhere until more devices than places were in use TOGETHER in several
//! rounds; a change of protocol or network overlaps in one round at most. Then the devices that came last are closed,
//! and opened again as soon as a place is free. A device that is closed never holds a place.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A device of an account as one round saw it on one server and protocol
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub user: i64,
    pub node: String,
    pub proto: String,
    /// what tells it from another device there: the address of a WireGuard key, the network of an Xray user, the login
    /// of a Hysteria2 user ("" where they cannot be told apart)
    pub dev: String,
    /// the addresses it comes from there (dropped when it has no place)
    pub addrs: Vec<String>,
    /// when this stretch of use began (0 = in this round, as far as the server knows)
    pub since: i64,
    /// when it last moved data (0 = not since the last round: its connection is open and quiet)
    pub last: i64,
}

/// What one sync round knows besides the devices
pub struct Round<'a> {
    /// the servers that answered
    pub answered: &'a HashSet<String>,
    /// (server, protocol) whose list is complete: a device that is not in it has closed its connection
    pub lists: &'a HashSet<(String, String)>,
    /// account → places (0 = no limit)
    pub max: &'a HashMap<i64, i64>,
    pub now: i64,
}

/// (server, protocol, device)
type Key = (String, String, String);

#[derive(Clone, Debug, Default)]
struct Dev {
    since: i64,
    /// when it last moved data
    last: i64,
    /// it was in the last answer of its server
    open: bool,
    addrs: BTreeSet<String>,
}

/// An account with more devices at once than places
#[derive(Clone, Debug, Default, PartialEq)]
struct Full {
    /// the devices that came first and go on
    keep: BTreeSet<Key>,
    /// the ones that have no place, with their addresses
    out: BTreeMap<Key, BTreeSet<String>>,
}

impl Full {
    fn kept_at(&self, node: &str, proto: &str) -> usize {
        self.keep
            .iter()
            .filter(|k| k.0 == node && k.1 == proto)
            .count()
    }
}

#[derive(Default)]
struct Account {
    devs: HashMap<Key, Dev>,
    /// rounds in which more devices than places were in use (one less for every round in which they were not)
    over: u32,
    full: Option<Full>,
}

#[derive(Default)]
pub struct Places {
    accounts: HashMap<i64, Account>,
    /// when each server last answered
    heard: HashMap<String, i64>,
    /// when the accounts were last judged
    judged: i64,
    /// which keys and logins are really used, and which only an app's ping
    pub real: Real,
}

/// How long a device counts as there after the last data it moved: WireGuard's keepalives come every 25 s and the rounds
/// 30 s apart
pub const LIVE_FOR: i64 = 75;
/// … and after how long without data it is a new one when it comes back
const NEW_AFTER: i64 = 120;
/// The accounts are judged over windows of at least this long (a quick extra round is no second window)
const WINDOW: i64 = 25;
/// In how many windows more devices than places must have been in use before one is closed: a change of the protocol, the
/// server or the network is one, and going back is another one two windows later
const TOGETHER: u32 = 3;
/// How long the devices of a server that stopped answering are still counted: one that is gone for good must not keep
/// its users out of the others
const CARRY_FOR: i64 = 120;
/// The device of traffic nobody is listed for (Xray does not list a connection that comes through the server itself, like
/// a tunnel's, and none that was closed within a second)
pub const UNLISTED: &str = "?";
/// Shown as connected without the next word of it (a little more than one round)
const SHOWN_FOR: i64 = 35;
/// The most addresses kept of one device
const MAX_ADDRS: usize = 64;

/// The places of every account
pub fn all() -> std::sync::MutexGuard<'static, Places> {
    static P: std::sync::OnceLock<std::sync::Mutex<Places>> = std::sync::OnceLock::new();
    P.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

impl Places {
    /// One sync round. True when an account's devices were closed or opened: the servers have to hear of it.
    pub fn round(&mut self, seen: &[Seen], r: &Round) -> bool {
        let now = r.now;
        // the clock was set back: nothing may lie in the future, or it would stand still until then
        self.judged = self.judged.min(now);
        for n in r.answered {
            self.heard.insert(n.clone(), now);
        }
        self.heard.retain(|_, t| now - *t < 86_400);
        self.real.known.retain(|_, v| now - v.last < NEW_AFTER);
        // an account that is gone takes everything it had with it
        self.accounts.retain(|u, _| r.max.contains_key(u));
        for a in self.accounts.values_mut() {
            for (k, d) in a.devs.iter_mut() {
                d.open &= !r.answered.contains(&k.0);
                d.last = d.last.min(now);
            }
        }
        for s in seen.iter().filter(|s| r.max.contains_key(&s.user)) {
            let key = (s.node.clone(), s.proto.clone(), s.dev.clone());
            let a = self.accounts.entry(s.user).or_default();
            let d = a.devs.entry(key).or_default();
            d.open = true;
            let last = s.last.min(now);
            if last > d.last {
                if last - d.last >= NEW_AFTER {
                    d.since = if s.since > 0 { s.since.min(now) } else { now };
                    d.addrs.clear();
                }
                d.last = last;
            }
            for x in &s.addrs {
                if d.addrs.len() < MAX_ADDRS {
                    d.addrs.insert(x.clone());
                }
            }
        }
        // a window ends: the devices that moved data in it were in use together
        let window = (now - self.judged >= WINDOW).then(|| {
            let from = self.judged;
            self.judged = now;
            from
        });
        let mut changed = false;
        for (u, a) in self.accounts.iter_mut() {
            let max = r.max.get(u).copied().unwrap_or(0);
            changed |= a.judge(*u, max, window, r, &self.heard);
            a.devs.retain(|_, d| now - d.last < NEW_AFTER || d.open);
        }
        self.accounts
            .retain(|_, a| !a.devs.is_empty() || a.full.is_some());
        changed
    }

    /// Servers that are switched off or removed serve nobody
    pub fn keep_nodes(&mut self, keep: impl Fn(&str) -> bool) {
        for a in self.accounts.values_mut() {
            a.devs.retain(|k, _| keep(&k.0));
        }
    }

    fn full(&self, user: i64) -> Option<&Full> {
        self.accounts.get(&user)?.full.as_ref()
    }

    /// An account has a device without a place: the rounds come quicker, so a place that frees up opens soon
    pub fn busy(&self) -> bool {
        self.accounts.values().any(|a| a.full.is_some())
    }

    /// Is this server and protocol closed for the account (none of the devices that go on is there)?
    pub fn is_closed(&self, user: i64, node: &str, proto: &str) -> bool {
        self.full(user).is_some_and(|f| f.kept_at(node, proto) == 0)
    }

    /// The accounts a server's protocol is closed for
    pub fn closed_on(&self, node: &str, proto: &str) -> Vec<i64> {
        let mut v: Vec<i64> = self
            .accounts
            .iter()
            .filter(|(_, a)| a.full.as_ref().is_some_and(|f| f.kept_at(node, proto) == 0))
            .map(|(u, _)| *u)
            .collect();
        v.sort_unstable();
        v
    }

    /// How many devices the account may have on this server and protocol (None = as many as come)
    pub fn places_on(&self, user: i64, node: &str, proto: &str) -> Option<i64> {
        self.full(user).map(|f| f.kept_at(node, proto) as i64)
    }

    /// The devices without a place on a server's protocol where another one of their account goes on: (account, device)
    pub fn out_on(&self, node: &str, proto: &str) -> Vec<(i64, String)> {
        self.outs(node, proto)
            .map(|(u, k, _)| (u, k.2.clone()))
            .collect()
    }

    /// … and the addresses they come from: (account, address)
    pub fn drops_on(&self, node: &str, proto: &str) -> Vec<(i64, String)> {
        let mut v: Vec<(i64, String)> = self
            .outs(node, proto)
            .flat_map(|(u, _, addrs)| addrs.iter().map(move |x| (u, x.clone())))
            .collect();
        v.sort();
        v
    }

    fn outs<'a>(
        &'a self,
        node: &'a str,
        proto: &'a str,
    ) -> impl Iterator<Item = (i64, &'a Key, &'a BTreeSet<String>)> + 'a {
        self.accounts
            .iter()
            .filter_map(|(u, a)| Some((*u, a.full.as_ref()?)))
            .filter(move |(_, f)| f.kept_at(node, proto) > 0)
            .flat_map(move |(u, f)| {
                f.out
                    .iter()
                    .filter(move |(k, _)| k.0 == node && k.1 == proto)
                    .map(move |(k, addrs)| (u, k, addrs))
            })
    }

    /// The connections of every account that the panel shows: (account, server, protocol, devices)
    pub fn shown(&self, now: i64) -> Vec<(i64, String, String, i64)> {
        let mut m: BTreeMap<(i64, &str, &str), i64> = BTreeMap::new();
        for (u, a) in &self.accounts {
            for k in a.shown(now) {
                *m.entry((*u, k.0.as_str(), k.1.as_str())).or_default() += 1;
            }
        }
        m.into_iter()
            .map(|((u, n, p), c)| (u, n.to_string(), p.to_string(), c))
            .collect()
    }
}

impl Account {
    fn is_out(&self, k: &Key) -> bool {
        self.full.as_ref().is_some_and(|f| f.out.contains_key(k))
    }

    /// Opens the account when a place is free, closes the devices that have none. True when something changed.
    fn judge(
        &mut self,
        who: i64,
        max: i64,
        window: Option<i64>,
        r: &Round,
        heard: &HashMap<String, i64>,
    ) -> bool {
        let max = usize::try_from(max).unwrap_or(0);
        if max == 0 {
            self.over = 0;
            return self.full.take().is_some();
        }
        let mut changed = false;
        if self
            .full
            .as_ref()
            .is_some_and(|f| self.in_use(f, r, heard) < max.min(f.keep.len()))
        {
            eprintln!("devices: account {}: a place is free again", who);
            self.full = None;
            self.over = 0;
            changed = true;
        }
        // a device that is out and comes with a new address stays out
        if let Some(f) = self.full.as_mut() {
            for (k, addrs) in f.out.iter_mut() {
                let had = addrs.len();
                addrs.extend(self.devs.get(k).into_iter().flat_map(|d| d.addrs.clone()));
                changed |= addrs.len() != had;
            }
        }
        let Some(from) = window else {
            return changed;
        };
        let mut together: Vec<(i64, Key)> = self
            .devices()
            .filter(|(_, d)| d.last > from)
            .map(|(k, d)| (d.since, k.clone()))
            .collect();
        if together.len() <= max {
            self.over = self.over.saturating_sub(1);
            return changed;
        }
        self.over += 1;
        if self.over < TOGETHER {
            return changed;
        }
        // who came first goes on (the same start: by server and protocol, so every round decides the same way)
        together.sort();
        let mut f = self.full.take().unwrap_or_default();
        f.keep = together.drain(..max).map(|(_, k)| k).collect();
        f.out.extend(together.into_iter().map(|(_, k)| {
            let addrs = self
                .devs
                .get(&k)
                .map(|d| d.addrs.clone())
                .unwrap_or_default();
            (k, addrs)
        }));
        eprintln!(
            "devices: account {}: more than its {} in use together: closed {}",
            who,
            max,
            f.out
                .keys()
                .map(|k| format!("{} {} {}", k.0, k.1, k.2))
                .collect::<Vec<_>>()
                .join(", ")
        );
        self.full = Some(f);
        self.over = 0;
        true
    }

    /// How many of the places are really in use: the devices there on the servers and protocols of the ones that go on
    /// (a phone that changed its network is another device on the same place)
    fn in_use(&self, f: &Full, r: &Round, heard: &HashMap<String, i64>) -> usize {
        let pairs: BTreeSet<(&str, &str)> = f
            .keep
            .iter()
            .map(|k| (k.0.as_str(), k.1.as_str()))
            .collect();
        pairs
            .into_iter()
            .map(|(node, proto)| {
                let there = self
                    .devs
                    .iter()
                    .filter(|(k, d)| {
                        k.0 == node
                            && k.1 == proto
                            && !f.out.contains_key(*k)
                            // (the tries of a device that is out are traffic without an address too)
                            && (k.2 != UNLISTED || f.keep.contains(*k))
                            && is_there(k, d, r, heard)
                    })
                    .count();
                there.min(f.kept_at(node, proto))
            })
            .sum()
    }

    /// The devices that are not closed
    fn devices(&self) -> impl Iterator<Item = (&Key, &Dev)> + '_ {
        self.devs.iter().filter(move |(k, _)| !self.is_out(k))
    }

    /// The devices shown as connected: the ones that moved data in the last round, else the one that did last
    fn shown(&self, now: i64) -> Vec<&Key> {
        let fresh: Vec<&Key> = self
            .devices()
            .filter(|(_, d)| now - d.last < SHOWN_FOR)
            .map(|(k, _)| k)
            .collect();
        if !fresh.is_empty() {
            return fresh;
        }
        self.devices()
            .filter(|(_, d)| d.last > 0 && (now - d.last < LIVE_FOR || d.open))
            .max_by_key(|(k, d)| (d.last, (*k).clone()))
            .map(|(k, _)| k)
            .into_iter()
            .collect()
    }
}

/// A device that holds a place: it moved data lately and did not close its connection. A server that does not answer
/// says nothing about it: what it had stays for a while.
fn is_there(k: &Key, d: &Dev, r: &Round, heard: &HashMap<String, i64>) -> bool {
    if !r.answered.contains(&k.0) {
        return heard
            .get(&k.0)
            .is_some_and(|t| r.now - t < CARRY_FOR && t - d.last < LIVE_FOR);
    }
    let closed = !d.open && r.lists.contains(&(k.0.clone(), k.1.clone()));
    !closed && r.now - d.last < LIVE_FOR
}

/// This much from a key or a login: somebody is there. An app's ping is a series of handshakes: 20 of them, 40 where the
/// direct way and the tunnel have one key, 3 to 12 KB with their padding, and it may come again half a minute later
const IN_USE: i64 = 24_576;
/// Data this long after the last that was noted is noted again (seconds): a phone's keepalives come every 25 s, and a quick
/// extra round is not the next one
const NEXT_AFTER: i64 = 20;
/// Noted this often, it is an idle phone's keepalives
const NOTED: u32 = 3;

/// A key or a login in use, or just an app's ping? The apps "ping" a server with real handshakes or a login, then nothing:
/// that is no device. It is one once it moved `IN_USE`, at once or bit by bit, or a little `NOTED` times (an idle phone's
/// keepalives, for about a minute), and stays one while anything moves.
#[derive(Default)]
pub struct Real {
    /// by (account, server, protocol)
    known: HashMap<(i64, String, String), Use>,
}

/// What came from one key or login without a pause of `NEW_AFTER`
struct Use {
    /// when data last came, and when that was last noted
    last: i64,
    noted: i64,
    times: u32,
    bytes: i64,
    real: bool,
}

impl Use {
    fn new(now: i64) -> Use {
        Use {
            last: now,
            noted: now,
            times: 1,
            bytes: 0,
            real: false,
        }
    }
}

impl Real {
    pub fn moved(&mut self, user: i64, node: &str, proto: &str, bytes: i64, now: i64) -> bool {
        if bytes <= 0 {
            return false;
        }
        let e = self
            .known
            .entry((user, node.to_string(), proto.to_string()))
            .or_insert_with(|| Use::new(now));
        // quiet for long: new again
        if now - e.last >= NEW_AFTER {
            *e = Use::new(now);
        }
        e.last = now;
        e.bytes = e.bytes.saturating_add(bytes);
        if now - e.noted >= NEXT_AFTER {
            e.noted = now;
            e.times += 1;
        }
        e.real |= e.bytes >= IN_USE || e.times >= NOTED;
        e.real
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The servers' reports of one account, round after round (30 s apart)
    struct World {
        places: Places,
        now: i64,
        max: HashMap<i64, i64>,
        nodes: HashSet<String>,
        lists: HashSet<(String, String)>,
    }

    impl World {
        fn new(max: i64) -> World {
            World {
                places: Places::default(),
                now: 1_000_000,
                max: HashMap::from([(1, max)]),
                nodes: ["de", "tr", "x:de"].map(String::from).into(),
                lists: [("de", "hy2"), ("tr", "hy2")]
                    .map(|(a, b)| (a.to_string(), b.to_string()))
                    .into(),
            }
        }

        /// One round later, with these devices moving data ("server protocol device")
        fn round(&mut self, active: &[&str]) -> bool {
            self.later(30, active, &[])
        }

        fn later(&mut self, secs: i64, active: &[&str], quiet: &[&str]) -> bool {
            self.now += secs;
            let seen: Vec<Seen> = active
                .iter()
                .map(|d| (d, true))
                .chain(quiet.iter().map(|d| (d, false)))
                .map(|(d, active)| {
                    let v: Vec<&str> = d.splitn(3, ' ').collect();
                    Seen {
                        user: 1,
                        node: v[0].into(),
                        proto: v[1].into(),
                        dev: v.get(2).copied().unwrap_or("").into(),
                        addrs: v.get(2).map(|x| x.to_string()).into_iter().collect(),
                        since: 0,
                        last: if active { self.now } else { 0 },
                    }
                })
                .collect();
            self.places.round(
                &seen,
                &Round {
                    answered: &self.nodes,
                    lists: &self.lists,
                    max: &self.max,
                    now: self.now,
                },
            )
        }

        fn open(&self) -> bool {
            !self.places.busy()
        }

        fn closed(&self, node: &str, proto: &str) -> bool {
            self.places.is_closed(1, node, proto)
        }
    }

    /// What a customer with one device does all day. None of it may close anything.
    #[test]
    fn a_change_of_protocol_server_or_network_closes_nothing() {
        let mut w = World::new(1);
        let day = [
            "de wg",
            "de wg",
            "x:de xray 5.1",
            "x:de xray 5.1",
            "x:de xray 9.9",
            "x:de xray 9.9",
            "de hy2",
            "de hy2",
            "de hy2 1",
            "de hy2 1",
            "tr awg",
            "tr awg",
        ];
        for d in day.windows(2) {
            // the round in which it changed saw both
            assert!(!w.round(&[d[0], d[1]]), "{:?}", d);
            assert!(!w.round(&[d[1]]));
            assert!(w.open(), "{:?}", d);
        }
        // between Wi-Fi and mobile data and back, every other round
        for _ in 0..20 {
            assert!(!w.round(&["x:de xray 5.1", "x:de xray 9.9"]));
            assert!(!w.round(&["x:de xray 9.9"]));
        }
        assert!(w.open());
    }

    #[test]
    fn two_devices_at_once_on_one_place_the_second_is_closed_until_the_first_leaves() {
        let mut w = World::new(1);
        w.round(&["de wg"]);
        w.round(&["de wg", "tr hy2"]);
        w.round(&["de wg", "tr hy2"]);
        assert!(w.open(), "two rounds could be a change back and forth");
        assert!(w.round(&["de wg", "tr hy2"]));
        // the first goes on, everything else is closed
        assert!(!w.closed("de", "wg"));
        assert!(w.closed("tr", "hy2") && w.closed("x:de", "xray") && w.closed("tr", "wg"));
        assert_eq!(w.places.closed_on("x:de", "xray"), vec![1]);
        for _ in 0..10 {
            assert!(!w.round(&["de wg"]));
        }
        // it leaves: WireGuard says no goodbye, its place is free when nothing moved for a while
        assert!(!w.round(&[]) && !w.round(&[]));
        assert!(w.round(&[]));
        assert!(w.open() && !w.closed("tr", "hy2"));
    }

    /// Until 4.2 a device that was held out kept the account «in use» with its own attempts, for ever
    #[test]
    fn a_device_without_a_place_never_holds_one() {
        let mut w = World::new(1);
        for _ in 0..4 {
            w.round(&["x:de xray 5.1", "x:de xray 9.9"]);
        }
        assert_eq!(
            w.places.drops_on("x:de", "xray"),
            vec![(1, "9.9".to_string())]
        );
        assert!(!w.closed("x:de", "xray"));
        // the first one is gone, the second keeps trying
        for _ in 0..2 {
            assert!(!w.round(&["x:de xray 9.9"]));
        }
        assert!(w.round(&["x:de xray 9.9"]));
        assert!(w.open() && w.places.drops_on("x:de", "xray").is_empty());
        // … and is an ordinary device from then on
        for _ in 0..5 {
            assert!(!w.round(&["x:de xray 9.9"]));
        }
        assert!(w.open());
    }

    /// Seen in the live test of 4.3: the tries of the device that was held out are over within a second, so Xray lists no
    /// address for them; they counted as the one that had left
    #[test]
    fn the_tries_of_a_device_that_is_out_hold_no_place() {
        let mut w = World::new(1);
        for _ in 0..4 {
            w.round(&["x:de xray 5.1", "x:de xray 9.9"]);
        }
        assert!(!w.open());
        for i in 0..3 {
            assert_eq!(w.round(&["x:de xray ?"]), i == 2);
        }
        assert!(w.open());
        // … unless traffic without an address is what goes on: a phone that comes through the tunnel
        let mut w = World::new(1);
        w.round(&["x:de xray ?"]);
        for _ in 0..3 {
            w.round(&["x:de xray ?", "x:de xray 9.9"]);
        }
        for _ in 0..8 {
            assert!(!w.round(&["x:de xray ?"]));
        }
        assert_eq!(
            w.places.drops_on("x:de", "xray"),
            vec![(1, "9.9".to_string())]
        );
    }

    #[test]
    fn the_device_that_goes_on_may_change_its_network() {
        let mut w = World::new(1);
        for _ in 0..4 {
            w.round(&["de wg 1.1.1.1:5", "de wg 2.2.2.2:6"]);
        }
        assert_eq!(
            w.places.drops_on("de", "wg"),
            vec![(1, "2.2.2.2:6".to_string())]
        );
        // another address of the first phone: still the one place, and still not open for the second
        for _ in 0..8 {
            assert!(!w.round(&["de wg 3.3.3.3:7"]));
        }
        assert!(!w.open());
        // the second comes from a new address: closed as well once it was there together with the first
        for i in 0..3 {
            assert_eq!(w.round(&["de wg 3.3.3.3:7", "de wg 2.2.2.2:9"]), i == 2);
        }
        assert_eq!(
            w.places.drops_on("de", "wg"),
            vec![(1, "2.2.2.2:6".to_string()), (1, "2.2.2.2:9".to_string())]
        );
    }

    #[test]
    fn a_login_that_closed_frees_its_place_at_once() {
        let mut w = World::new(1);
        for _ in 0..4 {
            w.round(&["de hy2 0", "de hy2 1"]);
        }
        assert_eq!(w.places.out_on("de", "hy2"), vec![(1, "1".to_string())]);
        assert_eq!(w.places.places_on(1, "de", "hy2"), Some(1));
        // quiet but open: the place is held for a while
        assert!(!w.later(10, &[], &["de hy2 0"]));
        assert!(!w.open());
        // closed: free in the next round
        assert!(w.later(10, &[], &[]));
        assert!(w.open());
        // quiet for long, its connection still open: the place is not held for ever
        let mut w = World::new(1);
        for _ in 0..4 {
            w.round(&["de hy2 0", "de hy2 1"]);
        }
        for i in 0..3 {
            assert_eq!(w.later(30, &[], &["de hy2 0"]), i == 2);
        }
    }

    #[test]
    fn two_places_serve_two_and_no_third() {
        let mut w = World::new(2);
        for _ in 0..6 {
            assert!(!w.round(&["de wg", "tr hy2 0"]));
        }
        for _ in 0..3 {
            w.round(&["de wg", "tr hy2 0", "x:de xray 5.1"]);
        }
        assert!(w.closed("x:de", "xray") && !w.closed("de", "wg") && !w.closed("tr", "hy2"));
        // one of the two leaves: the third may come
        w.later(10, &["de wg"], &[]);
        assert!(w.open());
        // without a limit nothing is ever closed, and lifting the limit opens at once
        for _ in 0..3 {
            w.round(&["de wg", "tr hy2 0", "x:de xray 5.1"]);
        }
        assert!(!w.open());
        w.max.insert(1, 0);
        assert!(w.round(&["de wg"]) && w.open());
    }

    #[test]
    fn a_quick_extra_round_is_no_second_window() {
        let mut w = World::new(1);
        w.round(&["de wg"]);
        for _ in 0..12 {
            w.later(2, &["de wg", "tr wg"], &[]);
        }
        assert!(w.open(), "24 seconds");
    }

    #[test]
    fn a_silent_server_keeps_its_devices_for_a_while() {
        let mut w = World::new(1);
        for _ in 0..4 {
            w.round(&["de wg", "tr wg"]);
        }
        assert!(w.closed("tr", "wg"));
        w.nodes.remove("de");
        for i in 0..4 {
            assert_eq!(w.round(&[]), i == 3, "round {}", i);
        }
        assert!(w.open());
        // a server that was removed holds nothing
        let mut w = World::new(1);
        for _ in 0..4 {
            w.round(&["de wg", "tr wg"]);
        }
        w.places.keep_nodes(|n| n != "de");
        assert!(w.later(1, &[], &[]) && w.open());
    }

    #[test]
    fn a_deleted_account_leaves_nothing_behind() {
        let mut w = World::new(1);
        for _ in 0..4 {
            w.round(&["de wg", "tr wg"]);
        }
        w.max.clear();
        w.later(1, &[], &[]);
        w.max.insert(1, 1);
        assert!(w.open() && !w.closed("tr", "wg"));
        assert!(w.places.shown(w.now).is_empty());
    }

    #[test]
    fn what_is_shown_is_what_is_in_use() {
        let mut w = World::new(1);
        w.round(&["de wg"]);
        let one = |n: &str, p: &str| vec![(1, n.to_string(), p.to_string(), 1)];
        assert_eq!(w.places.shown(w.now), one("de", "wg"));
        // a round without its keepalive: still shown; the new one takes its place in the next
        w.round(&[]);
        assert_eq!(w.places.shown(w.now), one("de", "wg"));
        w.round(&["x:de xray 5.1"]);
        assert_eq!(w.places.shown(w.now), one("x:de", "xray"));
        for _ in 0..4 {
            w.round(&[]);
        }
        assert!(w.places.shown(w.now).is_empty());
        // Hysteria2's connection is open and quiet: connected
        w.later(30, &["de hy2 0"], &[]);
        for _ in 0..9 {
            w.later(30, &[], &["de hy2 0"]);
        }
        assert_eq!(w.places.shown(w.now), one("de", "hy2"));
        // the device without a place is not
        for _ in 0..3 {
            w.round(&["de hy2 0", "tr wg"]);
        }
        assert_eq!(w.places.shown(w.now), one("de", "hy2"));
    }

    #[test]
    fn an_apps_ping_is_no_device() {
        let mut r = Real::default();
        // one handshake (~240 bytes), then nothing, and minutes later again
        for t in [1000, 1300, 1600] {
            assert!(!r.moved(1, "n", "wg", 240, t));
            assert!(!r.moved(1, "n", "wg", 0, t + 30));
        }
        // data, then only keepalives
        assert!(r.moved(2, "n", "wg", 50_000, 1000));
        assert!(!r.moved(2, "n", "wg", 0, 1001));
        assert!(r.moved(2, "n", "wg", 64, 1030));
        // an idle phone after the panel started: keepalives round after round; a quick extra round changes nothing
        assert!(!r.moved(3, "n", "wg", 96, 1000));
        assert!(!r.moved(3, "n", "wg", 32, 1001));
        assert!(!r.moved(3, "n", "wg", 96, 1031));
        assert!(!r.moved(3, "n", "wg", 32, 1040));
        assert!(r.moved(3, "n", "wg", 96, 1060));
        // quiet for long: new again, with nothing left of what it had moved
        assert!(!r.moved(3, "n", "wg", 96, 1200));
        assert!(!r.moved(3, "n", "wg", 24_000, 1231));
    }

    /// The app measures a server with 20 handshakes, 40 where the direct way and the tunnel have one key, each padded
    #[test]
    fn a_series_of_handshakes_is_no_device() {
        let mut r = Real::default();
        const SERIES: [i64; 3] = [20 * 148, 40 * 148, 40 * (148 + 150)];
        for (user, bytes) in (1..).zip(SERIES) {
            for proto in ["wg", "awg"] {
                // the list is measured again 25 seconds later, and again after a few minutes
                for t in [1000, 1025, 1300, 1325] {
                    assert!(!r.moved(user, "n", proto, bytes, t), "{} at {}", bytes, t);
                }
            }
        }
        // somebody who loads a page is one at once, also when the rounds come quickly and each has a part of it
        assert!(r.moved(8, "n", "wg", 24_576, 1000));
        assert!(!r.moved(9, "n", "awg", 10_000, 1000));
        assert!(!r.moved(9, "n", "awg", 10_000, 1010));
        assert!(r.moved(9, "n", "awg", 10_000, 1020));
        assert!(r.moved(9, "n", "awg", 32, 1050));
    }
}
