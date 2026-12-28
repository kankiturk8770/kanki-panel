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

/// The deletions under way, `by` seconds later
fn aged(app: &App, by: i64) {
    let m: std::collections::HashMap<String, i64> = removed_ids(app)
        .into_iter()
        .map(|(k, at)| (k, at - by))
        .collect();
    app.db
        .set("tun_removed", &serde_json::to_string(&m).unwrap());
}

/// 4.6.3: deleted is deleted. Of a server that is off nothing is kept, not for a moment (it was 60 days). One that is
/// connected is known until it was told and is silent: neither its id nor its key is anywhere then
#[test]
fn a_deleted_server_that_is_off_is_forgotten_at_once_and_a_connected_one_once_it_is_silent() {
    let app = crate::test_app();
    let (on, off, never) = (
        util::rand_token(8),
        util::rand_token(8),
        util::rand_token(8),
    );
    test_seen_ago(&on, "4.6.3", 5);
    test_seen_ago(&off, "4.6.3", CONNECTED_SECS + 5);
    mark_removed(&app, &off, "t2");
    mark_removed(&app, &never, "t3");
    assert_eq!(app.db.keys_with("tun_removed"), Vec::<String>::new());
    mark_removed(&app, &on, "t1");
    assert_eq!(removed_token(&app, &on).as_deref(), Some("t1"));
    // its uninstall takes longer, or failed once: as long as it asks, it is told
    for _ in 0..4 {
        aged(&app, REMOVED_SECS - 5);
        drop_old_removed(&app);
        assert_eq!(removed_token(&app, &on).as_deref(), Some("t1"));
        note_gone(&app, &on);
    }
    aged(&app, REMOVED_SECS);
    drop_old_removed(&app);
    assert_eq!(app.db.keys_with("tun_removed"), Vec::<String>::new());
}

/// The tunnel controller did not answer when the server was deleted: the deletion waits for it (else the server's tunnels
/// stay there), and is forgotten once the controller has done it
#[test]
fn a_deletion_the_tunnel_controller_has_not_done_yet_is_not_forgotten() {
    use crate::tunnelapi::{client, test_set_agents};
    let app = crate::test_app();
    client::save(
        &app,
        &client::ApiCfg {
            url: "https://192.0.2.1:7443".into(),
            key: "k".repeat(40),
            pin: "ab".repeat(32),
        },
    )
    .unwrap();
    // off, and the controller was not read since the panel started: its bare id waits, its key does not
    mark_removed(&app, "bye", "t");
    assert_eq!(removed_token(&app, "bye"), None);
    drop_old_removed(&app);
    assert!(was_removed(&app, "bye"));
    test_set_agents(&["ir", "bye"]);
    drop_old_removed(&app);
    assert!(was_removed(&app, "bye"));
    test_set_agents(&["ir"]);
    drop_old_removed(&app);
    assert!(!was_removed(&app, "bye"));
}
