use super::*;

fn u(n: &str, p: &'static str, port: u16) -> Use {
    Use {
        node: n.into(),
        proto: p,
        port,
    }
}

/// A dead server moved to a new machine: the same command identity, a fresh join, the same ports;
/// joining again keeps the node, its cores and ports (no second node, nothing switched off)
#[tokio::test]
async fn a_replaced_machine_comes_back_as_the_same_server() {
    use tower::ServiceExt;
    let app = crate::test_app();
    // a session is needed to replace a machine: an API token (even with every scope) is not a login
    let key = crate::util::rand_token(40);
    app.db.exec("INSERT INTO api_tokens(name,hash,prefix,scopes,created,expires) VALUES('t',?1,'kk',?2,?3,?4)", &[&crate::util::sha256_hex(&key), &"admin", &now(), &(now() + 3600)]).unwrap();
    let de = new_server(
        &app,
        "Germany".into(),
        "abroad".into(),
        "de.example.com".into(),
        Some(true),
        true,
    );
    let mut list = tp::servers(&app);
    list.push(de.clone());
    tp::save_servers(&app, &list);
    let info = json!({ "wg_port": "51820", "awg_port": "51821", "hy2_port": "8443" });
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,info,online) VALUES('node-de','Germany','https://de.example.com:2096','de.example.com','t',?1,1)", &[&info.to_string()]).unwrap();
    joined(&app, &de.id, "node-de");
    let _ = crate::cores::set(&app, "node-de", "hy2", false);
    let before = tp::servers(&app)
        .into_iter()
        .find(|s| s.id == de.id)
        .unwrap();
    assert!(before.join.is_empty() && before.node == "node-de");
    let hy2_on = !crate::cores::is_off(&app, "node-de", "hy2");
    // an API token is not enough (the machine's whole identity is handed out)
    let call = |auth: &'static str, body: Value| {
        let app = app.clone();
        let id = de.id.clone();
        async move {
            let r = axum::http::Request::post(format!("/api/servers/{}/replace", id))
                .header("authorization", auth)
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body.to_string()))
                .unwrap();
            let res = crate::api::master_router(app).oneshot(r).await.unwrap();
            let st = res.status();
            let b = axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap();
            (
                st,
                serde_json::from_slice::<Value>(&b).unwrap_or(Value::Null),
            )
        }
    };
    let bearer: &'static str = Box::leak(format!("Bearer {}", key).into_boxed_str());
    let (st, _) = call(bearer, json!({ "addr": "5.6.7.8" })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let tok = crate::util::rand_token(40);
    app.db.exec("INSERT INTO sessions(id,username,hash,created,expires,last_seen) VALUES('s1','admin',?1,?2,?3,?2)", &[&crate::util::sha256_hex(&tok), &now(), &(now() + 3600)]).unwrap();
    let auth: &'static str = Box::leak(format!("Bearer {}", tok).into_boxed_str());
    let (st, v) = call(auth, json!({ "addr": "5.6.7.8" })).await;
    assert_eq!(st, StatusCode::OK, "{}", v);
    let cmd = v["command"].as_str().unwrap();
    let s = tp::servers(&app)
        .into_iter()
        .find(|s| s.id == de.id)
        .unwrap();
    assert!(s.replace && !s.join.is_empty() && s.addr == "5.6.7.8");
    assert!(
        cmd.contains(&format!("KANKI_TUNNEL='{}:{}'", s.id, s.token))
            && cmd.contains(&format!("KANKI_JOIN='{}'", s.join))
    );
    assert!(cmd.contains(&format!(
        "KANKI_PORTS='{}'",
        before
            .ports
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(",")
    )));
    assert!(cmd.contains("KANKI_DOMAIN='de.example.com'"));
    assert_eq!(
        join_server(&app, &s.join).map(|x| x.id),
        Some(de.id.clone())
    );
    // one registration at a time holds the server's token; a failed one gives it back
    let held = claim_join(&app, &s.join).unwrap();
    assert!(claim_join(&app, &s.join).is_none() && join_server(&app, &s.join).is_none());
    give_join_back(&app, &held);
    assert_eq!(claim_join(&app, &s.join).map(|x| x.id), Some(de.id.clone()));
    // the new machine joins: the same node, nothing switched off, the ports kept
    joined(&app, &de.id, "node-de");
    let after = tp::servers(&app)
        .into_iter()
        .find(|s| s.id == de.id)
        .unwrap();
    assert!(
        !after.replace
            && after.join.is_empty()
            && after.node == "node-de"
            && after.ports == before.ports
    );
    assert_eq!(!crate::cores::is_off(&app, "node-de", "hy2"), hy2_on);
    assert_eq!(app.db.nodes().len(), 1);
}

/// The cores ticked in «Add server» go in its command and are the ones switched on when it joins
#[test]
fn the_chosen_cores_are_switched_on_when_the_server_joins() {
    let app = crate::test_app();
    let mut de = new_server(
        &app,
        "Germany".into(),
        "abroad".into(),
        String::new(),
        Some(true),
        true,
    );
    de.cores = clean_cores(&json!(["awg", "wg", "nope", "ovpn"]));
    assert_eq!(de.cores, vec!["wg", "awg"]);
    let mut list = tp::servers(&app);
    list.push(de.clone());
    tp::save_servers(&app, &list);
    assert!(
        command(&app, &de).ends_with("bash /tmp/kanki-install.sh --cores=wg,awg"),
        "{}",
        command(&app, &de)
    );
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,info,online) VALUES('n1','Germany','https://de.example.com:2096','de.example.com','t','{}',1)", &[]).unwrap();
    joined(&app, &de.id, "n1");
    assert!(!crate::cores::is_off(&app, "n1", "wg") && !crate::cores::is_off(&app, "n1", "awg"));
    assert!(crate::cores::is_off(&app, "n1", "hy2"));
    // a server from before (no cores chosen): everything off, as it always was; its command is the same
    let old = new_server(
        &app,
        "Old".into(),
        "abroad".into(),
        String::new(),
        Some(true),
        true,
    );
    assert!(!command(&app, &old).contains("--cores"));
    let mut list = tp::servers(&app);
    list.push(old.clone());
    tp::save_servers(&app, &list);
    joined(&app, &old.id, "n2");
    assert!(["wg", "awg", "hy2"]
        .iter()
        .all(|c| crate::cores::is_off(&app, "n2", c)));
}

#[test]
fn a_server_abroad_gets_what_was_ticked_and_one_in_iran_only_the_agent() {
    let app = crate::test_app();
    let add = |loc: &str, vpn: Option<bool>, with: bool| {
        new_server(&app, loc.into(), loc.into(), String::new(), vpn, with)
    };
    // nothing to serve and no VPN core ticked, or in Iran whatever is asked: only the server agent
    for s in [
        add("abroad", Some(false), false),
        add("iran", Some(false), false),
        add("iran", Some(true), true),
    ] {
        assert!(
            s.ports.is_empty() && s.join.is_empty() && !s.vpn && agent_only(&s),
            "{}",
            s.loc
        );
        let cmd = command(&app, &s);
        assert!(
            cmd.contains("KANKI_TUNNEL=")
                && !cmd.contains("KANKI_JOIN")
                && !cmd.contains("KANKI_PORTS"),
            "{}",
            s.loc
        );
    }
    // a VPN core ticked abroad: the VPN part comes too
    let full = add("abroad", None, true);
    assert!(
        full.ports.len() == PROTOS.len() && !full.join.is_empty() && full.vpn && !agent_only(&full)
    );
    assert!(command(&app, &full).contains("KANKI_JOIN="));
    // no core can be switched on in Iran later either, by the switch or by «Install VPN»
    let ir = add("iran", None, false);
    tp::save_servers(&app, std::slice::from_ref(&ir));
    let st = cores_state(&app, &ir.id);
    for c in SWITCH_CORES {
        assert_eq!(st["cores"][c]["can"].as_bool(), Some(false), "{}", c);
    }
    assert_eq!(
        ask_vpn_install(&app, &ir.id, true, None, &["wg"])
            .unwrap_err()
            .0,
        StatusCode::CONFLICT
    );
}

#[test]
fn a_core_switched_on_that_is_not_there_gets_a_port_and_keeps_it() {
    let app = crate::test_app();
    let node = |installed: Value| {
        let mut n = app.db.node("n1").unwrap();
        n.info = json!({ "installed": installed }).to_string();
        n
    };
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,info,online) VALUES('n1','DE','https://de.example.com:2096','de.example.com','t','{}',1)", &[]).unwrap();
    crate::cores::all_off(&app, "n1");
    crate::cores::set(&app, "n1", "wg", false).unwrap();
    let n = node(json!(["wg"]));
    assert!(missing_cores(&app, &n, &crate::api::node_info(&n)).is_empty());
    // Hysteria2 switched on: asked for, alone, with a port of its range that stays the same on the next round
    crate::cores::set(&app, "n1", "hy2", false).unwrap();
    let a = missing_cores(&app, &n, &crate::api::node_info(&n));
    assert_eq!(a.keys().collect::<Vec<_>>(), vec!["hy2"]);
    assert!(a["hy2"] >= 8443);
    assert_eq!(missing_cores(&app, &n, &crate::api::node_info(&n)), a);
    let n = node(json!(["wg", "hy2"]));
    assert!(missing_cores(&app, &n, &crate::api::node_info(&n)).is_empty());
    // a server from before 4.0 names none: it is not asked to install anything
    assert!(missing_cores(&app, &n, &json!({})).is_empty());
}

#[test]
fn only_one_port_twice_on_the_same_server_is_a_clash() {
    // the same port on different servers: each its own machine, no clash
    let uses = vec![
        u("local", "wg", 51820),
        u("local", "hy2", 8443),
        u("a", "wg", 51819),
        u("a", "hy2", 8443),
        u("b", "hy2", 8443),
    ];
    assert!(clashes(&uses).is_empty());
    // two cores of one server on one port: a clash
    let c = clashes(&[u("a", "wg", 1), u("a", "awg", 1), u("b", "wg", 1)]);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].0, 1);
    assert_eq!(
        c[0].1,
        vec![("a".to_string(), "wg"), ("a".to_string(), "awg")]
    );
}

#[test]
fn the_program_is_given_only_for_a_token_in_the_headers() {
    let app = crate::test_app();
    let tok = "agent-token-0123456789abcdef";
    let srv = |signed_dl: bool| tp::TServer {
        id: "s1".into(),
        token: tok.into(),
        signed_dl,
        ..Default::default()
    };
    tp::save_servers(&app, &[srv(false)]);
    // each case from an address of its own (the failure limit is per address)
    let hdr = |ip: &str, id: &str, t: &str| {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", ip.parse().unwrap());
        if !id.is_empty() {
            h.insert("x-kanki-id", id.parse().unwrap());
        }
        if !t.is_empty() {
            h.insert("x-kanki-token", t.parse().unwrap());
        }
        h
    };
    let code = |r: Result<(), Response>| r.err().map(|r| r.status().as_u16()).unwrap_or(200);
    assert_eq!(code(dl_ok(&app, &hdr("198.51.100.1", "s1", tok))), 200);
    // the token of another server, a wrong one, none, one too short to be a token
    assert_eq!(code(dl_ok(&app, &hdr("198.51.100.2", "s2", tok))), 403);
    assert_eq!(
        code(dl_ok(
            &app,
            &hdr("198.51.100.2", "s1", "agent-token-0123456789abcdeX")
        )),
        403
    );
    assert_eq!(code(dl_ok(&app, &hdr("198.51.100.2", "", ""))), 403);
    assert_eq!(code(dl_ok(&app, &hdr("198.51.100.2", "s1", "short"))), 403);
    // an agent that signs its downloads: its bare token opens nothing any more
    tp::save_servers(&app, &[srv(true)]);
    assert_eq!(code(dl_ok(&app, &hdr("198.51.100.3", "s1", tok))), 403);
    // a server's join token, while it is valid
    let joining = |exp: i64| tp::TServer {
        join: "join-token-0123456789abcdef".into(),
        join_exp: exp,
        ..srv(true)
    };
    tp::save_servers(&app, &[joining(now() + 600)]);
    assert_eq!(
        code(dl_ok(
            &app,
            &hdr("198.51.100.4", "", "join-token-0123456789abcdef")
        )),
        200
    );
    tp::save_servers(&app, &[joining(now() - 1)]);
    assert_eq!(
        code(dl_ok(
            &app,
            &hdr("198.51.100.4", "", "join-token-0123456789abcdef")
        )),
        403
    );
    // guessing: refused after DL_MAX_FAILS wrong tokens, the right one too, other addresses not
    for i in 0..DL_MAX_FAILS {
        assert_eq!(
            code(dl_ok(
                &app,
                &hdr(
                    "198.51.100.5",
                    "s1",
                    &format!("wrong-token-0123456789-{:04}", i)
                )
            )),
            403
        );
    }
    tp::save_servers(&app, &[srv(false)]);
    assert_eq!(code(dl_ok(&app, &hdr("198.51.100.5", "s1", tok))), 429);
    assert_eq!(code(dl_ok(&app, &hdr("198.51.100.6", "s1", tok))), 200);
}

#[test]
fn a_server_behind_in_any_program_has_an_update_ready() {
    let app = crate::test_app();
    let srv = |id: &str| tp::TServer {
        id: id.into(),
        name: id.to_uppercase(),
        ..Default::default()
    };
    // the seen agents are shared by every test: ids of its own
    let ids = ["upd-same", "upd-kt", "upd-old", "upd-off"];
    tp::save_servers(&app, &ids.map(srv));
    tp::test_seen("upd-same", crate::VERSION);
    tp::test_seen("upd-kt", crate::VERSION);
    tp::test_seen("upd-old", "3.9.0");
    crate::tunnelapi::test_agents(&[
        (crate::tunnelapi::PANEL_AGENT, "4.3.0"),
        ("upd-same", "4.3.0"),
        ("upd-kt", "4.2.0"),
        // its agent said nothing to the panel: it could not take the update
        ("upd-off", "4.2.0"),
    ]);
    let list = list_json(&app);
    let ready = |k: &str| {
        let rows = list["servers"].as_array().unwrap();
        rows.iter().find(|r| r["key"] == k).unwrap()["update"].clone()
    };
    assert_eq!(ready("local"), false);
    assert_eq!(ready("upd-same"), false);
    assert_eq!(ready("upd-kt"), true, "its kanki-tunnel is behind");
    assert_eq!(ready("upd-old"), true, "its panel program is behind");
    assert_eq!(ready("upd-off"), false);
}

#[test]
fn tokens_of_a_server_are_shown_only_to_a_login() {
    let app = crate::test_app();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    // an API token with every scope is still no login
    app.db
            .exec("INSERT INTO api_tokens(name,hash,prefix,scopes,created,expires) VALUES('t',?1,'kk',?2,?3,?4)", &[&crate::util::sha256_hex("kk_api_token"), &"admin", &now(), &(now() + 600)])
            .unwrap();
    let with = |t: &str| {
        let mut h = HeaderMap::new();
        h.insert("authorization", format!("Bearer {}", t).parse().unwrap());
        h
    };
    tp::save_servers(
        &app,
        &[tp::TServer {
            id: "s1".into(),
            token: "agent-token-0123456789abcdef".into(),
            ..Default::default()
        }],
    );
    for h in [HeaderMap::new(), with("kk_api_token"), with("not-a-token")] {
        let r = rt.block_on(add(
            State(app.clone()),
            h.clone(),
            Json(json!({ "name": "x", "address": "1.2.3.4" })),
        ));
        assert!(
            matches!(r.status().as_u16(), 401 | 403),
            "add: {}",
            r.status()
        );
        let r = rt.block_on(command_again(State(app.clone()), h, Path("s1".to_string())));
        assert!(
            matches!(r.status().as_u16(), 401 | 403),
            "command again: {}",
            r.status()
        );
    }
    // nothing was added or changed
    assert_eq!(tp::servers(&app).len(), 1);
    assert_eq!(tp::servers(&app)[0].token, "agent-token-0123456789abcdef");
}

#[test]
fn a_refused_port_change_is_a_failure() {
    // the answer per protocol (3.85)
    let v = json!({"ok": true, "status": {"wg": {"ok": true}, "hy2": {"ok": false, "error": "UDP port 8444 is already in use"}}});
    assert_eq!(port_moved(&v, "wg"), Ok(()));
    assert_eq!(
        port_moved(&v, "hy2"),
        Err("UDP port 8444 is already in use".to_string())
    );
    // an older agent: its error list names the protocol, so only that one failed
    let old = json!({"ok": true, "errors": ["hy2: busy"]});
    assert_eq!(port_moved(&old, "wg"), Ok(()));
    assert_eq!(port_moved(&old, "hy2"), Err("hy2: busy".to_string()));
    // a refusal of the whole change, or no answer worth the name: nothing moved
    assert_eq!(
        port_moved(
            &json!({"ok": false, "error": "ports must all be different"}),
            "awg"
        ),
        Err("ports must all be different".to_string())
    );
    assert!(port_moved(&json!({"error": "x"}), "wg").is_err());
    assert!(port_moved(&json!({"ok": false}), "wg").is_err());
    assert!(port_moved(&json!("garbage"), "wg").is_err());
}

#[test]
fn a_clash_on_one_server_is_ended_and_other_servers_are_left() {
    let u = |n: &str, p: &'static str, port: u16| Use {
        node: n.into(),
        proto: p,
        port,
    };
    // the second core of "a" on 51820 moves (it was skipped: `first == u.node`); "b" on the same number stays
    let uses = vec![
        u("a", "wg", 51820),
        u("a", "awg", 51820),
        u("b", "wg", 51820),
    ];
    let mut t: HashSet<u16> = [51820].into_iter().collect();
    let m = plan_moves(&uses, &mut t, None);
    assert_eq!(m.len(), 1, "{:?}", m);
    assert_eq!((m[0].0.as_str(), m[0].1, m[0].2), ("a", "awg", 51820));
    assert!(m[0].3 != 51820 && m[0].3 > 0 && t.contains(&m[0].3));
    // three cores on one port: two move, each to its own port
    let uses = vec![u("a", "wg", 1), u("a", "awg", 1), u("a", "hy2", 1)];
    let mut t: HashSet<u16> = [1].into_iter().collect();
    let m = plan_moves(&uses, &mut t, None);
    assert_eq!(m.len(), 2);
    assert_ne!(m[0].3, m[1].3);
    // only one server asked: the clash on another is left for it
    let uses = vec![
        u("a", "wg", 1),
        u("a", "awg", 1),
        u("b", "wg", 2),
        u("b", "hy2", 2),
    ];
    let m = plan_moves(&uses, &mut HashSet::new(), Some("b"));
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].0, "b");
    // no clash: nothing moves
    assert!(plan_moves(
        &[u("a", "wg", 1), u("a", "awg", 2)],
        &mut HashSet::new(),
        None
    )
    .is_empty());
}

#[test]
fn the_installer_is_built_in() {
    assert!(INSTALL_SH.starts_with("#!/usr/bin/env bash"));
    assert!(INSTALL_SH.contains("KANKI_PORTS"));
}

/// a moved server keeps every planned port the new machine does not report, and takes each it does
#[test]
fn ports_merge_slot_by_slot() {
    assert_eq!(
        merge_ports(&[51820, 51821, 8443], &[0, 0, 0]),
        vec![51820, 51821, 8443]
    );
    assert_eq!(
        merge_ports(&[51820, 51821, 8443], &[0, 40000, 0]),
        vec![51820, 40000, 8443]
    );
    assert_eq!(merge_ports(&[51820], &[1, 2, 3]), vec![1, 2, 3]);
    assert_eq!(merge_ports(&[], &[]), vec![0; PROTOS.len()]);
}

/// an edit with one refused field changes nothing: the tunnel name is not saved before a bad address is refused
/// Regression: Xray ticked in «Add server» was never installed (no config for a server without an inbound
/// and a domain, nor while Xray itself was off), while its switch showed on
#[tokio::test]
async fn xray_ticked_when_adding_runs_at_once() {
    use tower::ServiceExt;
    let app = crate::test_app();
    let t = crate::auth::test_session(&app);
    let r = axum::http::Request::builder()
        .method("POST")
        .uri("/api/servers")
        .header("authorization", format!("Bearer {}", t))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "203.0.113.72")
        .body(axum::body::Body::from(
            json!({ "name": "Germany", "loc": "abroad", "cores": ["xray", "hy2"] }).to_string(),
        ))
        .unwrap();
    let res = crate::api::master_router(app.clone())
        .oneshot(r)
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let v: Value = serde_json::from_slice(&body).unwrap();
    let id = v["id"].as_str().unwrap().to_string();
    assert!(crate::xray::panel::cfg_for(&app, &id).is_some());
    assert_eq!(
        cores_state(&app, &id)["cores"]["xray"]["on"],
        true,
        "the switch shows what runs"
    );
    // switched off from the server: no config, the switch shows off
    crate::access::set_agent_off(&app, &id, "xray", true).unwrap();
    assert!(crate::xray::panel::cfg_for(&app, &id).is_none());
    assert_eq!(cores_state(&app, &id)["cores"]["xray"]["on"], false);
}

#[tokio::test]
async fn a_refused_edit_changes_nothing() {
    use tower::ServiceExt;
    let app = crate::test_app();
    let t = crate::auth::test_session(&app);
    let put = |id: &str, body: Value| {
        let r = axum::http::Request::builder()
            .method("PUT")
            .uri(format!("/api/servers/{}", id))
            .header("authorization", format!("Bearer {}", t))
            .header("content-type", "application/json")
            .header("x-forwarded-for", "203.0.113.71")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        crate::api::master_router(app.clone()).oneshot(r)
    };
    let res = put(
        "local",
        json!({ "tunnel": { "name": "Finland" }, "addr": "ir.example.com:8443", "name": "New" }),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(!crate::twin::all(&app).contains_key("local"));
    assert_eq!(app.db.get("tun_local_addr"), "");
    let res = put(
        "local",
        json!({ "tunnel": { "name": "<b>" }, "addr": "ir.example.com" }),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(app.db.get("tun_local_addr"), "");
    let res = put("node:n-missing", json!({ "name": "x" })).await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    // the same edit with a good address is kept whole
    let res = put(
        "local",
        json!({ "tunnel": { "name": "Finland" }, "addr": "ir.example.com" }),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        crate::twin::all(&app).get("local").map(|o| o.name.clone()),
        Some("Finland".into())
    );
    assert_eq!(app.db.get("tun_local_addr"), "ir.example.com");
}

/// removing a server that is not there answers 404 and tracks nothing
#[test]
fn removing_a_missing_node_is_not_found() {
    let app = crate::test_app();
    let before = tp::servers(&app).len();
    match purge_server(&app, "node:n-missing") {
        Err((code, _)) => assert_eq!(code, StatusCode::NOT_FOUND),
        Ok(r) => panic!("a missing node was removed: {}", r),
    }
    assert_eq!(tp::servers(&app).len(), before);
}
