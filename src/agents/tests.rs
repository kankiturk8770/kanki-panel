use super::*;

fn st(server: &str, what: &str, tunnel: &str) -> Step {
    Step {
        server: server.into(),
        name: server.into(),
        what: what.into(),
        tunnel: tunnel.into(),
        state: "wait".into(),
        ping: now(),
        gone: 0,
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
    note_gone("rt_a");
    note_gone("rt_a");
    let r = removal(&rid).unwrap();
    assert!(r.steps.iter().all(|s| s.state == "wait"));
    note_report("rt_c", false);
    note_gone("rt_a");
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
