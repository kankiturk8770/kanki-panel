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

/// 4.6.3: deleted is deleted. A server that is off when it is deleted is not kept for 60 days in case it comes back: after
/// `REMOVED_SECS` neither its id nor its token is anywhere. One that answers late in that time is told to the end
#[test]
fn a_deleted_server_is_forgotten_after_a_quarter_of_an_hour() {
    let app = crate::test_app();
    let (late, off) = (util::rand_token(8), util::rand_token(8));
    mark_removed(&app, &late, "t1");
    mark_removed(&app, &off, "t2");
    aged(&app, REMOVED_SECS - 5);
    drop_old_removed(&app);
    assert!(was_removed(&app, &late) && was_removed(&app, &off));
    assert_eq!(removed_token(&app, &off).as_deref(), Some("t2"));
    // back in the last seconds: its agent needs three answers in a row
    note_gone(&app, &late);
    aged(&app, 10);
    drop_old_removed(&app);
    assert_eq!(removed_token(&app, &late).as_deref(), Some("t1"));
    assert!(!was_removed(&app, &off));
    assert_eq!(removed_token(&app, &off), None);
    note_gone(&app, &late);
    note_gone(&app, &late);
    aged(&app, REMOVED_SECS + 1);
    drop_old_removed(&app);
    assert_eq!(
        app.db.keys_with("tun_removed"),
        Vec::<String>::new(),
        "nothing of either is kept"
    );
}

/// The tunnel controller did not answer when the server was deleted: the deletion waits for it (else the server's tunnels
/// stay there), and is forgotten once the controller has done it
#[test]
fn a_deletion_the_tunnel_controller_has_not_done_yet_is_not_forgotten() {
    use crate::tunnelapi::{client, test_set_agents};
    let app = crate::test_app();
    mark_removed(&app, "bye", "t");
    client::save(
        &app,
        &client::ApiCfg {
            url: "https://192.0.2.1:7443".into(),
            key: "k".repeat(40),
            pin: "ab".repeat(32),
        },
    )
    .unwrap();
    aged(&app, REMOVED_SECS + 1);
    // not read since the panel started
    drop_old_removed(&app);
    assert!(was_removed(&app, "bye"));
    test_set_agents(&["ir", "bye"]);
    drop_old_removed(&app);
    assert!(was_removed(&app, "bye"));
    test_set_agents(&["ir"]);
    drop_old_removed(&app);
    assert!(!was_removed(&app, "bye"));
}
