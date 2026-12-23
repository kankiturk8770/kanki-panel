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
