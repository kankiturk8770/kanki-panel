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
    let users = HashMap::from([("pw-ali".to_string(), "ali".to_string())]);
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

/// A new link gives the account new passwords: who logged in with the old one is ended, under the same name
#[test]
fn a_new_password_ends_what_the_old_one_let_in() {
    let none = HashSet::new();
    let map = |v: &[(&str, &str)]| -> HashMap<String, String> {
        v.iter()
            .map(|(p, u)| (p.to_string(), u.to_string()))
            .collect()
    };
    let t0 = Instant::now();
    let was = map(&[("old", "ali"), ("old-code", "ali"), ("pw", "sara")]);
    let new = map(&[("new", "ali"), ("new-code", "ali"), ("pw", "sara")]);
    let mut m = Meter::default();
    m.take("p1", &traffic(&[]), &open(&[]), 100);
    for (user, pass) in [("ali", "old"), ("sara", "pw")] {
        let id = let_in(&mut m, user, open(&[]), None, &none, t0, 100).unwrap();
        m.came_with(&id, pass.to_string());
    }
    m.take("p1", &traffic(&[]), &open(&["ali", "sara"]), 105);
    m.started_with(&was);
    assert!(m.to_end(&was, &none).is_empty());
    assert_eq!(m.to_end(&new, &none), ["ali"]);
    // the customer with the new link is let in beside it, and stays
    m.ended.insert("ali".into());
    let o = open(&["ali", "sara"]);
    let id = let_in(&mut m, "ali", o, None, &none, t0 + LISTED_AFTER, 106).unwrap();
    m.came_with(&id, "new".into());
    m.take("p1", &traffic(&[]), &open(&["ali", "ali~1", "sara"]), 110);
    assert_eq!(
        (id.as_str(), m.to_end(&new, &none)),
        ("ali~1", vec!["ali".to_string()])
    );

    // this program was started again meanwhile: what was open before came with the passwords of then, also when Hysteria
    // could not be read in the first round
    let mut m = Meter::default();
    m.started_with(&was);
    m.take("p1", &traffic(&[]), &open(&["ali", "sara"]), 120);
    m.started_with(&new);
    assert_eq!(m.to_end(&new, &none), ["ali"]);
    // a server that kept no list goes by the name, as before
    let mut m = Meter::default();
    m.started_with(&map(&[]));
    m.take("p1", &traffic(&[]), &open(&["ali", "reza"]), 120);
    m.started_with(&new);
    assert_eq!(m.to_end(&new, &none), ["reza"]);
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

/// The app's ping asks for one or two pages, and its connection stays open for up to a minute after its program is gone
#[test]
fn a_ping_that_leaves_its_connection_open_is_no_device() {
    let mut m = Meter::default();
    m.take("p1", &traffic(&[]), &open(&[]), 100);
    let all = open(&["one", "two", "few", "page", "long", "film"]);
    let at = |m: &mut Meter, t: i64, v: [i64; 6]| {
        let ids = ["one", "two", "few", "page", "long", "film"];
        let moved: Vec<(&str, i64)> = ids.into_iter().zip(v).collect();
        m.take("p1", &traffic(&moved), &all, t);
        let mut who: Vec<String> = m.logins(t).into_keys().collect();
        who.sort();
        who
    };
    // a ping of one page and of two, one a byte short of a device, a page and a film: all within the first seconds
    let first = [1_500, 4_000, 16_383, 30_000, 5_000, 65_536];
    assert_eq!(at(&mut m, 105, first), ["film", "page"]);
    assert_eq!(at(&mut m, 110, first), ["film", "page"]);
    // somebody who goes on is a device as soon as it is more than a ping
    let more = [1_500, 4_000, 16_383, 30_000, 16_384, 65_536];
    assert_eq!(at(&mut m, 115, more), ["film", "long", "page"]);
    // half a minute without a byte: what was over within seconds and small is not somebody who is there
    assert_eq!(at(&mut m, 134, more), ["film", "long", "page"]);
    assert_eq!(at(&mut m, 135, more), ["film", "long"]);
    assert_eq!(at(&mut m, 165, more), ["film", "long"]);
    // … until it moves data again
    let back = [1_500, 4_000, 16_383, 31_000, 16_384, 65_536];
    assert_eq!(at(&mut m, 170, back), ["film", "long", "page"]);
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
        futures_util::future::join_all(users.iter().map(|u| d.login(u, &all, || h.ask()))).await;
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
