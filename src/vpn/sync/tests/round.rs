use super::*;
use crate::counted::Counted;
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
    let none = HashSet::new();
    let at = |uid: i64, rx: i64, st: &PeerStat| {
        key_devices((uid, "kd", "wg"), st, rx, (9_900, 100), &none)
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
    assert_eq!(at(-101, 50_000, &st), [("".to_string(), 0, 9_993)]);
    // nothing came: it is there and quiet
    assert_eq!(at(-101, 0, &st), [("".to_string(), 0, 0)]);
    // a phone that changed its network: still one
    st.eps = vec![ep("1.1.1.1:1", 9_000, 9_890), ep("2.2.2.2:2", 9_892, 9_899)];
    st.flips = 1;
    assert_eq!(at(-101, 50_000, &st).len(), 1);
    st.flips = 4;
    assert_eq!(
        at(-101, 50_000, &st),
        [
            ("1.1.1.1".to_string(), 9_100, 9_990),
            ("2.2.2.2".to_string(), 9_992, 9_999)
        ]
    );
    // the second one's app was started again: the same device from another port, and both ports are its addresses
    st.eps.push(ep("2.2.2.2:3", 9_895, 9_900));
    let d = key_devices((-101, "kd", "wg"), &st, 50_000, (9_900, 100), &none);
    assert_eq!((d.len(), d[1].since, d[1].last), (2, 9_992, 10_000));
    assert_eq!(d[1].addrs, ["2.2.2.2:2", "2.2.2.2:3"]);
    // two phones in one home: only the port tells them apart
    st.eps = vec![
        ep("[2001:db8::1]:1", 9_000, 9_890),
        ep("[2001:db8::1]:2", 9_892, 9_899),
    ];
    let d = key_devices((-101, "kd", "wg"), &st, 50_000, (9_900, 100), &none);
    assert_eq!((d.len(), d[1].dev.as_str()), (2, "[2001:db8::1]:2"));
    // an app's ping: a handshake and nothing else
    assert_eq!(at(-102, 180, &st)[0].2, 0);
    // … or 20 of them, on both ways of one key: there and quiet, and no two devices either
    assert_eq!(at(-103, 11_920, &st), [("".to_string(), 0, 0)]);
    // a session that is over
    st.handshake = 9_700;
    assert!(at(-101, 50_000, &st).is_empty());
}

/// Through a tunnel the server sees the tunnel: one key's packets come from port after port of it, and the next user's come
/// from the same ones later. That is one device, and nobody is blocked for it
#[test]
fn what_comes_through_a_tunnel_is_one_device_and_never_blocked() {
    let app = crate::test_app();
    let n = node(&app);
    let u = app
        .db
        .create_user("tun", 0.0, 30, 1, "wg", "", "", 0)
        .unwrap();
    // an Iran server entered by address, one entered by name whose address was looked up
    crate::agents::save_servers(
        &app,
        &[crate::agents::TServer {
            id: "ir1".into(),
            addr: "5.6.7.8".into(),
            ..Default::default()
        }],
    );
    app.db.set("exit_geo", r#"{"srv:ir2":{"ip":"5.6.7.9"}}"#);
    let own = crate::agents::own_ips(&app);
    let ep = |a: &str| Ep {
        at: a.into(),
        first: 9_890,
        last: 9_899,
    };
    let devices = |eps: &[&str]| {
        let st = PeerStat {
            handshake: 9_850,
            flips: 6,
            eps: eps.iter().map(|a| ep(a)).collect(),
            ..Default::default()
        };
        key_devices((u.id, "n1", "wg"), &st, 50_000, (9_900, 100), &own)
            .into_iter()
            .map(|d| (d.dev, d.addrs))
            .collect::<Vec<_>>()
    };
    let one = [(String::new(), vec![])];
    for far in [
        ["127.0.0.1:40001", "127.0.0.1:40002"],
        ["10.88.3.2:1024", "100.64.0.1:1025"],
        ["[fd00::2]:1", "[::1]:2"],
        ["5.6.7.8:1024", "5.6.7.8:1025"],
        ["5.6.7.8:1024", "5.6.7.9:1024"],
        ["[::ffff:5.6.7.8]:1", "192.168.0.2:1"],
    ] {
        assert_eq!(devices(&far), one, "{:?}", far);
    }
    // a second phone that connects straight to the server is a device of its own, and the only one with an address
    assert_eq!(
        devices(&["5.6.7.8:1024", "1.2.3.4:9", "5.6.7.8:1025"]),
        [
            (String::new(), vec![]),
            ("1.2.3.4".to_string(), vec!["1.2.3.4:9".to_string()])
        ]
    );
    // addresses noted before the server was known to be ours do not reach the block list any more
    let mut p = Places::default();
    let (answered, lists) = (HashSet::from(["n1".to_string()]), HashSet::new());
    let max = HashMap::from([(u.id, 1)]);
    let seen = |dev: &str, addrs: &[&str], since: i64, last: i64| Seen {
        user: u.id,
        node: "n1".into(),
        proto: "wg".into(),
        dev: dev.into(),
        addrs: addrs.iter().map(|x| x.to_string()).collect(),
        since,
        last,
    };
    for i in 1..=4 {
        let now = 1_000 + i * 30;
        let round = Round {
            answered: &answered,
            lists: &lists,
            max: &max,
            now,
        };
        p.round(
            &[
                seen("9.9.9.9", &["9.9.9.9:1"], 901, now),
                seen("5.6.7.8", &["5.6.7.8:1024", "5.6.7.8:1025"], 902, now),
                seen("1.2.3.4", &["1.2.3.4:9"], 903, now),
            ],
            &round,
        );
    }
    let block = |own: &HashSet<IpAddr>| desired_for(&app, &p, &app.db.users(), &n, own).0.block;
    assert_eq!(
        block(&HashSet::new()).len(),
        3,
        "two devices without a place"
    );
    assert_eq!(block(&own), ["wg 1.2.3.4:9"]);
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
    let d = hy2_devices("n1", &old(90_000), &by_name, 10_001);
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
        t.count_off(&app, &n, &resp, &by_name);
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
    // how much was counted cannot be read any more: nothing counts twice, and it goes on from here
    app.db.set("hy2_prev_n1", "{\"run\":\"p2\",\"use");
    assert_eq!(round(c("p2", 5_000), None), 319);
    assert_eq!(round(c("p2", 5_010), None), 329);
}

/// One damaged account made the whole list read as empty: every server was given «nobody» and threw everyone out
#[tokio::test]
async fn servers_keep_their_users_while_the_accounts_cannot_be_read() {
    let app = crate::test_app();
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online,sync_state,endpoint_mode,accept_all) VALUES('n1','DE','http://127.0.0.1:1','','t',1,'synced','panel',1)", &[]).unwrap();
    let u = app
        .db
        .create_user("ok", 50.0, 30, 1, "wg,xray", "", "", 0)
        .unwrap();
    let state = || app.db.node("n1").unwrap().sync_state;
    app.db
        .exec("UPDATE users SET max_conn='two' WHERE id=?1", &[&u.id])
        .unwrap();
    sync_all(&app).await;
    assert_eq!(state(), "synced", "it was not asked");
    let mut x = crate::xray::panel::settings(&app);
    x.on = true;
    x.servers.push(crate::xray::panel::XServer {
        server: "local".into(),
        ..Default::default()
    });
    app.db.save_json("xray_cfg", &x);
    assert!(crate::xray::panel::cfg_for(&app, "local").is_err());
    // it can be read again: asked again (nothing answers there)
    app.db
        .exec("UPDATE users SET max_conn=2 WHERE id=?1", &[&u.id])
        .unwrap();
    sync_all(&app).await;
    assert_eq!(state(), "offline");
    assert!(crate::xray::panel::cfg_for(&app, "local")
        .unwrap()
        .is_some());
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
        let peers = app.db.node_peers(&n.id);
        let came = t.count(&app, &n, &resp, &mine, &HashMap::new(), &peers);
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
        let (req, ..) = desired_for(&app, p, &app.db.users(), &n, &HashSet::new());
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

/// A server deleted while it was being asked: its late answer writes nothing about it again (its traffic history came
/// back, and the next daily sweep had to find it)
#[tokio::test]
async fn a_server_deleted_during_a_round_stays_deleted() {
    use axum::routing::{get, post};
    let app = crate::test_app();
    let id = format!("n-{}", crate::util::rand_token(8));
    let (a, i) = (app.clone(), id.clone());
    let r = axum::Router::new()
        .route(
            "/agent/sync",
            post(|| async { axum::Json(serde_json::json!({ "wg": {}, "awg": {} })) }),
        )
        .route(
            "/agent/info",
            get(move || {
                let (a, i) = (a.clone(), i.clone());
                async move {
                    a.db.delete_node(&i).unwrap();
                    axum::Json(serde_json::json!({ "version": "4.6.1", "stats": { "net": { "if": "eth0", "rx": 1, "tx": 1, "boot": "b" } } }))
                }
            }),
        );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    let srv = tokio::spawn(async move { axum::serve(l, r).await });
    // its VPN is switched off: the round takes its users off and reads its counters
    app.db
        .exec(
            "INSERT INTO nodes(id,name,address,endpoint,token,online,enabled) VALUES(?1,'DE',?2,'','t',1,0)",
            &[&id, &addr],
        )
        .unwrap();
    sync_all(&app).await;
    srv.abort();
    assert!(
        app.db.node(&id).is_none(),
        "the round did not ask the server"
    );
    let back = crate::srvtraffic::forget(&app, |k| k.contains(&id));
    assert!(back.is_empty(), "{:?}", back);
}

/// A round reads a server's peers once, before it is asked, and counts by them: what is asked again meanwhile, or opened
/// a second time, is nothing. A user who is new there gets keys, and is counted by them in the same round
#[test]
fn a_round_reads_the_peers_of_a_server_once() {
    crate::secrets::init_for_tests();
    let app = crate::test_app();
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online,endpoint_mode,accept_all,info) VALUES('n1','DE','https://a','','t',1,'panel',1,'{\"wg_pub\":\"W\",\"awg_pub\":\"A\"}')", &[]).unwrap();
    let n = app.db.node("n1").unwrap();
    let make = |name: &str| {
        app.db
            .create_user(name, 50.0, 30, 1, "wg,awg", "", "", 0)
            .unwrap()
    };
    let (old, new) = (make("old"), make("new"));
    let had = app.db.ensure_peer(old.id, "n1", "wg").unwrap();
    app.db
        .exec(
            "UPDATE peers SET rx=1000, tx=500 WHERE user_id=?1",
            &[&old.id],
        )
        .unwrap();
    let gone = make("gone");
    let off = app.db.ensure_peer(gone.id, "n1", "awg").unwrap();
    app.db
        .exec("UPDATE users SET enabled=0 WHERE id=?1", &[&gone.id])
        .unwrap();

    let (req, map, peers) = desired_for(
        &app,
        &Places::default(),
        &app.db.users(),
        &n,
        &HashSet::new(),
    );
    assert_eq!((req.wg.len(), req.awg.len(), map.len()), (2, 2, 4));
    assert!(req
        .wg
        .iter()
        .any(|p| (&p.pubkey, &p.psk, &p.ip) == (&had.pubkey, &had.psk, &had.ip)));
    let made = app.db.peer(new.id, "n1", "wg").unwrap();
    assert!(req
        .wg
        .iter()
        .any(|p| p.pubkey == made.pubkey && p.psk == made.psk));
    assert_eq!(peers.len(), 5, "also the one that is switched off");
    assert_eq!(peers, app.db.node_peers("n1"));

    // from here on nothing of them can be read
    app.db.exec("DROP TABLE peers", &[]).unwrap();
    let st = |rx: i64, tx: i64| PeerStat {
        rx,
        tx,
        ..Default::default()
    };
    let resp = SyncResp {
        wg: HashMap::from([
            (had.pubkey.clone(), st(1_600, 900)),
            (made.pubkey.clone(), st(30, 4)),
            ("nobodys".to_string(), st(9, 9)),
        ]),
        awg: HashMap::from([(off.pubkey.clone(), st(70, 7))]),
        ..Default::default()
    };
    let mut t = Tally::default();
    let came = t.count(&app, &n, &resp, &map, &HashMap::new(), &peers);
    assert_eq!(
        t.add,
        HashMap::from([(old.id, 1_000), (new.id, 34), (gone.id, 77)])
    );
    assert_eq!(
        came,
        HashMap::from([(had.pubkey, 600), (made.pubkey, 30)]),
        "what came from each key it was given"
    );
    let mut w: Vec<_> = t
        .peers
        .iter()
        .map(|p| (p.uid, p.proto.as_str(), p.rx, p.tx))
        .collect();
    w.sort();
    let mut want = vec![
        (old.id, "wg", 1_600, 900),
        (new.id, "wg", 30, 4),
        (gone.id, "awg", 70, 7),
    ];
    want.sort();
    assert_eq!(w, want);
}
