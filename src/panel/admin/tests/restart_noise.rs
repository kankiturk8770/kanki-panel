use serde_json::json;

#[test]
fn refusals_while_the_panel_restarts_are_not_errors_but_others_are() {
    let mut l = vec![
        json!({"ts": 1000, "p": 6, "u": "init.scope", "m": "kanki-panel.service: Deactivated successfully."}),
        json!({"ts": 1001, "p": 3, "u": "caddy.service", "m": "{\"level\":\"error\",\"msg\":\"dial tcp 127.0.0.1:29332: connect: connection refused\"}"}),
        json!({"ts": 1003, "p": 6, "u": "init.scope", "m": "Started kanki-panel.service - Kanki (kanki-panel)."}),
        json!({"ts": 1040, "p": 3, "u": "caddy.service", "m": "{\"level\":\"error\",\"msg\":\"aborting with incomplete response\"}"}),
        // long after the restart: the panel is really down
        json!({"ts": 5000, "p": 3, "u": "caddy.service", "m": "{\"level\":\"error\",\"msg\":\"dial tcp 127.0.0.1:29332: connect: connection refused\"}"}),
        // another upstream (not the panel) refusing at the restart: a real error
        json!({"ts": 1002, "p": 3, "u": "caddy.service", "m": "dial tcp 127.0.0.1:8443: connect: connection refused"}),
    ];
    super::mark_restart_noise(&mut l, "29332");
    let p: Vec<i64> = l.iter().map(|x| x["p"].as_i64().unwrap()).collect();
    assert_eq!(p, vec![6, 6, 6, 6, 3, 3]);
    assert_eq!(l[1]["restart"], true);
    assert!(l[4].get("restart").is_none());
}
