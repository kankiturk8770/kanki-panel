use super::*;

fn st(server: &str, what: &str, tunnel: &str) -> Step {
    Step {
        server: server.into(),
        name: server.into(),
        what: what.into(),
        tunnel: tunnel.into(),
        state: "wait".into(),
        ping: now(),
    }
}

#[test]
fn steps_finish_as_servers_report() {
    let rid = track(
        "server",
        "x",
        vec![st("rt_a", "server", ""), st("rt_c", "xray", "")],
    );
    note_report("rt_c", true);
    step_gone("rt_a");
    step_gone("rt_a");
    let r = removal(&rid).unwrap();
    assert!(r.steps.iter().all(|s| s.state == "wait"));
    note_report("rt_c", false);
    step_gone("rt_a");
    let r = removal(&rid).unwrap();
    assert!(r.steps.iter().all(|s| s.state == "done"), "{:?}", r.steps);
}

#[test]
fn a_silent_server_shows_off() {
    let mut s = st("rt_off", "tunnel", "t");
    s.ping = now() - 120;
    let rid = track("tunnel", "t", vec![s]);
    assert_eq!(removal(&rid).unwrap().steps[0].state, "off");
}

/// A deleted server that was told three times has uninstalled itself: it is remembered a day, not two months. One that
/// is off keeps its tombstone (it has to hear it once it is back) until its time is over
#[test]
fn a_deleted_server_is_forgotten_once_it_uninstalled() {
    let app = crate::test_app();
    let (told_id, off) = (util::rand_token(8), util::rand_token(8));
    mark_removed(&app, &told_id, "t1");
    mark_removed(&app, &off, "t2");
    // it was off for weeks: nobody follows its removal any more when it comes back
    for _ in 0..3 {
        note_gone(&app, &told_id);
    }
    assert!(was_removed(&app, &told_id) && was_removed(&app, &off));
    // both a day and a bit older
    let aged = |by: i64| {
        let m: std::collections::HashMap<String, i64> = removed_ids(&app)
            .into_iter()
            .map(|(k, at)| (k, at - by))
            .collect();
        app.db
            .set("tun_removed", &serde_json::to_string(&m).unwrap());
    };
    aged(86_400 + 60);
    assert_eq!(drop_old_removed(&app), 1);
    assert!(!was_removed(&app, &told_id) && was_removed(&app, &off));
    assert_eq!(removed_token(&app, &told_id), None);
    assert_eq!(removed_token(&app, &off).as_deref(), Some("t2"));
    aged(60 * 86_400);
    assert_eq!(drop_old_removed(&app), 1);
    assert!(!app.db.get("tun_removed_tok").contains(&off));
}
