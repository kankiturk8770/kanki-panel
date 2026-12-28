#[test]
fn notes_from_many_threads_at_once_are_all_kept() {
    let app = crate::test_app();
    let u = app
        .db
        .create_user("alrace", 0.5, 1, 1, "wg,xray", "", "", 0)
        .unwrap();
    let hs: Vec<_> = (0..8)
        .map(|i| {
            let (a, u) = (app.clone(), u.clone());
            std::thread::spawn(move || {
                for _ in 0..25 {
                    super::note_after_limit(
                        &a,
                        &u,
                        if i % 2 == 0 { "DE · wg" } else { "TR · hy2" },
                        10,
                    );
                }
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    let v = super::after_limit_of(&app, u.id);
    assert_eq!(
        (v["src"]["DE · wg"].as_i64(), v["src"]["TR · hy2"].as_i64()),
        (Some(1000), Some(1000))
    );
    // a huge count does not wrap around
    super::note_after_limit(&app, &u, "DE · wg", i64::MAX);
    assert_eq!(
        super::after_limit_of(&app, u.id)["src"]["DE · wg"].as_i64(),
        Some(i64::MAX)
    );
}

#[test]
fn a_round_saves_its_counters_and_traffic_together_or_not_at_all() {
    use super::{save_round, PeerWrite};
    let app = crate::test_app();
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online,endpoint_mode,accept_all) VALUES('n1','DE','https://a','','t',1,'panel',1)", &[]).unwrap();
    let a = app
        .db
        .create_user("rnda", 10.0, 30, 1, "wg", "", "", 0)
        .unwrap();
    let b = app
        .db
        .create_user("rndb", 10.0, 30, 1, "wg", "", "", 0)
        .unwrap();
    app.db.exec("INSERT INTO peers(user_id,node_id,proto,privkey,pubkey,psk,ip) VALUES(?1,'n1','wg','k','PUBA','p','10.66.0.9')", &[&a.id]).unwrap();
    let peer = || app.db.peer(a.id, "n1", "wg").map(|p| (p.rx, p.tx));
    let used = |id: i64| app.db.user(id).map(|u| u.used_bytes);
    let writes = vec![PeerWrite {
        uid: a.id,
        node: "n1".into(),
        proto: "wg".into(),
        rx: 700,
        tx: 300,
    }];
    // the second user's write fails: the first one's counters must not move, or its bytes are lost for good
    app.db.exec(&format!("CREATE TRIGGER no_b BEFORE UPDATE ON users WHEN NEW.id={} BEGIN SELECT RAISE(ABORT,'refused'); END", b.id), &[]).unwrap();
    assert!(save_round(&app, &writes, &[], &[(a.id, 1000, 1, 5), (b.id, 50, 1, 5)]).is_err());
    assert_eq!((peer(), used(a.id)), (Some((0, 0)), Some(0)));
    app.db.exec("DROP TRIGGER no_b", &[]).unwrap();
    save_round(&app, &writes, &[], &[(a.id, 1000, 1, 5), (b.id, 50, 1, 5)]).unwrap();
    assert_eq!(
        (peer(), used(a.id), used(b.id)),
        (Some((700, 300)), Some(1000), Some(50))
    );
    // the total never wraps past the largest count
    app.db
        .exec(
            "UPDATE users SET used_bytes=?1 WHERE id=?2",
            &[&(i64::MAX - 5), &a.id],
        )
        .unwrap();
    save_round(&app, &[], &[], &[(a.id, 100, 1, 5)]).unwrap();
    assert_eq!(used(a.id), Some(i64::MAX));
}

#[test]
fn broken_counters_never_count_negative_or_wrap() {
    use super::peer_delta;
    assert_eq!(peer_delta(500, 500, 200, 300), 500);
    // the node's counters started again from 0
    assert_eq!(peer_delta(100, 0, 5000, 5000), 100);
    // a negative counter is nothing, not bytes taken back
    assert_eq!(peer_delta(-1_000_000, 10, 0, 0), 10);
    assert_eq!(peer_delta(i64::MAX, i64::MAX, 0, 0), i64::MAX);
    let mut m = std::collections::HashMap::new();
    super::add_to(&mut m, 1, i64::MAX);
    super::add_to(&mut m, 1, 5);
    super::add_to(&mut m, 2, -7);
    assert_eq!((m.get(&1), m.get(&2)), (Some(&i64::MAX), None));
}

#[test]
fn a_server_is_read_by_one_task_at_a_time_even_when_one_panics() {
    use super::Reading;
    let r = Reading::start("rd-1").unwrap();
    assert!(Reading::start("rd-1").is_none());
    assert!(std::thread::spawn(move || {
        let _r = r;
        panic!("reading failed");
    })
    .join()
    .is_err());
    // the mark went with the task
    assert!(Reading::start("rd-1").is_some());
}

#[test]
fn data_after_the_end_is_kept_by_source_and_goes_when_renewed() {
    let app = crate::test_app();
    let u = app
        .db
        .create_user("trial1", 0.5, 1, 1, "wg,xray", "", "", 0)
        .unwrap();
    super::note_after_limit(&app, &u, "Germany · wg", 1000);
    super::note_after_limit(&app, &u, "Germany · wg", 500);
    super::note_after_limit(&app, &u, "Turkey · xray", 0);
    let v = super::after_limit_of(&app, u.id);
    assert_eq!(v["src"]["Germany · wg"], 1500);
    assert!(v["src"]["Turkey · xray"].is_null());
    // xray / DNS counters name the server and protocol of their key
    app.db
        .exec(
            "UPDATE users SET used_bytes=?1 WHERE id=?2",
            &[&(1i64 << 30), &u.id],
        )
        .unwrap();
    for b in [0, 700] {
        crate::xray::usage::count_report(
            &app,
            "xray_prev_de1",
            &serde_json::json!({ "run": "r", "users": { u.id.to_string(): [b] } }),
        );
    }
    assert_eq!(super::after_limit_of(&app, u.id)["src"]["de1 · xray"], 700);
    // an active user's counters are not noted
    let ok = app
        .db
        .create_user("paid1", 50.0, 30, 1, "xray", "", "", 0)
        .unwrap();
    for b in [0, 700] {
        crate::xray::usage::count_report(
            &app,
            "xray_prev_de1",
            &serde_json::json!({ "run": "r", "users": { ok.id.to_string(): [b] } }),
        );
    }
    assert!(super::after_limit_of(&app, ok.id).is_null());
}

#[test]
fn what_was_noted_after_the_end_is_not_wiped_when_it_cannot_be_read() {
    let app = crate::test_app();
    let u = app
        .db
        .create_user("cut", 0.5, 1, 1, "wg", "", "", 0)
        .unwrap();
    app.db.set("after_limit", r#"{"7":{"src":{"DE"#);
    super::note_after_limit(&app, &u, "DE · wg", 5);
    super::keep_after_limit(&app, &[]);
    assert!(!super::forget_after_limit(&app, "DE"));
    assert_eq!(app.db.get("after_limit"), r#"{"7":{"src":{"DE"#);
    // a list that can be read: a user with data again, and one that is gone, leave it
    app.db.set("after_limit", "{}");
    super::note_after_limit(&app, &u, "DE · wg", 5);
    super::keep_after_limit(&app, std::slice::from_ref(&u));
    assert!(super::after_limit_of(&app, u.id).is_null());
}
