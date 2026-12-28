//! Tests of `cleanup`: what is deleted leaves nothing behind
use super::*;
use serde_json::json;

fn agent(app: &App, s: TServer) {
    let mut v = crate::agents::servers(app);
    v.push(s);
    crate::agents::save_servers(app, &v);
}

fn node(app: &App, id: &str, name: &str, address: &str, endpoint: &str) {
    app.db
        .exec(
            "INSERT INTO nodes(id,name,address,endpoint,token,online,enabled,endpoint_mode) VALUES(?1,?2,?3,?4,'t',1,1,'custom')",
            &[&id, &name, &address, &endpoint],
        )
        .unwrap();
}

fn endpoint(app: &App, id: &str) -> (String, String) {
    let n = app.db.node(id).unwrap();
    (n.endpoint, n.endpoint_mode)
}

/// Every place of the database that holds one of `words`: (table, the row)
fn found(app: &App, words: &[&str]) -> Vec<(String, String)> {
    let tables: Vec<String> = app
        .db
        .rows(
            "SELECT name FROM sqlite_master WHERE type='table'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let mut out = vec![];
    for t in tables {
        let rows: Vec<String> = app
            .db
            .rows(&format!("SELECT * FROM {}", t), [], |r| {
                let n = r.as_ref().column_count();
                let mut v: Vec<String> = vec![];
                for i in 0..n {
                    v.push(match r.get_ref(i)? {
                        rusqlite::types::ValueRef::Text(b) => String::from_utf8_lossy(b).into(),
                        x => format!("{:?}", x),
                    });
                }
                Ok(v.join("|"))
            })
            .unwrap();
        out.extend(
            rows.into_iter()
                .filter(|r| words.iter().any(|w| r.contains(w)))
                .map(|r| (t.clone(), r)),
        );
    }
    out
}

/// The admin deletes an Iran server that everything was made with: its id, its node, its name and its domains are nowhere
/// in the panel any more, and what led to them leads to the servers themselves again. Users keep what they used
#[tokio::test]
async fn a_deleted_server_is_nowhere_in_the_panel() {
    let app = crate::test_app();
    let tag = crate::util::rand_token(6).to_lowercase();
    let (sid, nid, live) = (
        format!("gone{tag}"),
        format!("node-{tag}"),
        format!("live{}", crate::util::rand_token(6)),
    );
    let dom = |x: &str| format!("{x}-{tag}.example.org");
    agent(
        &app,
        TServer {
            id: sid.clone(),
            name: format!("IRAN {tag}"),
            token: "secret".into(),
            addr: dom("addr"),
            domain: dom("dom"),
            cdn: dom("cdn"),
            node: nid.clone(),
            vpn: true,
            ..Default::default()
        },
    );
    agent(
        &app,
        TServer {
            id: live.clone(),
            name: "GERMANY".into(),
            node: "n-de".into(),
            vpn: true,
            ..Default::default()
        },
    );
    // the node of the deleted server is on this machine and nobody listens there: it is asked, in vain
    node(
        &app,
        &nid,
        &format!("IRAN {tag}"),
        "https://127.0.0.1:1",
        &dom("dom"),
    );
    node(
        &app,
        "n-de",
        "GERMANY",
        "https://192.0.2.7:2096",
        &dom("addr"),
    );
    node(&app, "local", "Main", "", &dom("dom"));
    app.db.set("endpoint", &format!("{}:443", dom("dom")));
    app.db
        .exec(
            "INSERT INTO users(id,username,code,nodes,used_bytes) VALUES(7,'u1','c1',?1,900)",
            &[&format!("{nid},n-de")],
        )
        .unwrap();
    app.db
        .exec(
            "INSERT INTO peers(user_id,node_id,proto,pubkey) VALUES(7,?1,'wg','k')",
            &[&nid],
        )
        .unwrap();
    // Xray: an inbound there, one elsewhere whose links go through it, WARP accounts, rules
    let ib = |id: &str, server: &str| json!({ "id": id, "server": server, "enabled": true, "protocol": "vless", "port": 443 });
    let mut through = ib("ib-live", &live);
    through["link_host"] = json!(dom("addr"));
    through["link_port"] = json!(8443);
    let gone_ib = format!("ib{tag}");
    let xray = json!({
        "on": true, "secret": "s",
        "servers": [{ "server": sid, "address": dom("xray") }, { "server": live }],
        "inbounds": [ib(&gone_ib, &sid), through],
        "outs": [{ "tag": "w", "kind": "warp", "more": { "warp": { sid.clone(): {}, live.clone(): {} } } }],
        "rule_list": [
            { "inbound": [gone_ib], "outbound": "w" },
            { "inbound": [gone_ib, "ib-live"], "outbound": "w" },
            { "domain": "example.net", "outbound": "w" },
        ],
    });
    app.db.set("xray_cfg", &xray.to_string());
    app.db.set(
        "xray_ibt",
        &json!({ gone_ib.clone(): 5, "ib-live": 6 }).to_string(),
    );
    // the subscription through it, orders, switches, counters, history, events
    app.db.set("sub_iran", &json!({ "server": sid, "domain": dom("sub"), "port": 443, "tunnel_port": 20000, "token": "tok" }).to_string());
    crate::agents::upkeep::order(
        &app,
        std::slice::from_ref(&sid),
        "deps",
        crate::agents::upkeep::now_ms(),
    );
    crate::agents::ask_update_one(&app, &sid);
    crate::access::set_agent_off(&app, &sid, "xray", true).unwrap();
    crate::cores::all_off(&app, &nid);
    app.db.set(&format!("hy2_prev_{nid}"), "{}");
    app.db.set(&format!("xray_prev_{sid}"), "{}");
    app.db.set(
        "direct_names",
        &json!({ nid.clone(): "ir", "n-de": "g" }).to_string(),
    );
    app.db.set("exit_geo", &json!({ nid.clone(): { "ip": "198.51.100.9", "cc": "IR" }, format!("srv:{sid}"): { "ip": "198.51.100.9", "cc": "IR" }, "n-de": { "ip": "192.0.2.7", "cc": "DE" } }).to_string());
    app.db.set(
        "node_sig",
        &json!({ nid.clone(): {}, "n-de": {} }).to_string(),
    );
    app.db.set(
        "after_limit",
        &json!({ "7": { "last": 5, "src": { format!("IRAN {tag} · hy2"): 7 } } }).to_string(),
    );
    crate::twin::put_opt(
        &app,
        &sid,
        crate::twin::check(&json!({ "name": "تانل ایران" })).unwrap(),
    );
    let net = |rx: i64| json!({ "if": "eth0", "rx": rx, "tx": rx, "boot": "b" });
    for (k, rx) in [
        (format!("a:{sid}"), 1),
        (format!("a:{sid}"), 900),
        (format!("n:{nid}"), 1),
        (format!("n:{nid}"), 900),
    ] {
        crate::srvtraffic::note(&app, &k, &net(rx));
    }
    for s in [sid.clone(), format!("node:{nid}")] {
        crate::events::acted(&app, &s, "reboot");
    }
    crate::events::did(&app, &live, "cores");
    crate::agents::test_seen_ago(&sid, "4.6.1", 60);
    crate::xray::panel::ingest(&app, &sid, &json!({ "active": true }));

    let words = [sid.as_str(), nid.as_str(), tag.as_str()];
    // it really is everywhere before
    let before = found(&app, &words);
    for t in ["nodes", "users", "peers", "events"] {
        assert!(before.iter().any(|x| x.0 == t), "not in {}", t);
    }
    assert!(
        before.iter().filter(|x| x.0 == "settings").count() >= 14,
        "{:#?}",
        before
    );

    let rid = crate::servers::purge_server(&app, &sid, 2).unwrap();

    // the server is off: nothing at all is left of it in the same moment, but what the one call to its VPN part needs …
    let left = found(&app, &words);
    let left: Vec<_> = left
        .iter()
        .filter(|x| !x.1.starts_with("node_sig|"))
        .collect();
    assert!(left.is_empty(), "{:#?}", left);
    // … and that goes when nobody answered it
    let answered = async {
        while crate::api::leaving_keys().contains(&nid) {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(20), answered)
        .await
        .unwrap();
    assert!(found(&app, &words).is_empty());
    // … and the admin is told that it is off, and what went
    let r = json!(crate::agents::removal(&rid).unwrap());
    let n = |what: &str| {
        let all = r["removed"].as_array().unwrap();
        all.iter()
            .find(|p| p["what"] == what)
            .map(|p| p["n"].clone())
    };
    assert_eq!(r["steps"][0]["state"], "off");
    for (what, many) in [
        ("agent", 1),
        ("vpn", 1),
        ("tunnels", 2),
        ("xray", 1),
        ("users", 1),
        ("relay", 1),
    ] {
        assert_eq!(n(what), Some(json!(many)), "{}: {:#}", what, r);
    }
    // the memory
    assert!(crate::agents::agent_state(&sid).is_none());
    assert!(!crate::xray::panel::watched(&app).iter().any(|x| x.0 == sid));
    assert!(crate::srvtraffic::forget(&app, |k| k.contains(&tag)).is_empty());
    // the others give their own address again
    assert_eq!(
        endpoint(&app, "n-de"),
        ("192.0.2.7".into(), "custom".into())
    );
    assert_eq!(endpoint(&app, "local"), ("".into(), "panel".into()));
    assert_eq!(crate::api::panel_endpoint(&app), "fi.example.com");
    let x = crate::xray::panel::settings(&app);
    assert_eq!(x.inbounds.len(), 1);
    assert_eq!(
        (x.inbounds[0].link_host.as_str(), x.inbounds[0].link_port),
        ("", 0)
    );
    // a rule for the deleted inbound alone went, the others stay and none became one for everything
    let rules: Vec<_> = x
        .rule_list
        .iter()
        .map(|r| (r.inbound.clone(), r.domain.clone()))
        .collect();
    assert_eq!(
        rules,
        [
            (vec!["ib-live".to_string()], "".to_string()),
            (vec![], "example.net".to_string())
        ]
    );
    assert!(x.outs[0].more.warp.contains_key(&live));
    // what belongs to the user and to the other server is untouched
    let u = app.db.users().remove(0);
    assert_eq!((u.used_bytes, u.nodes.as_str()), (900, "n-de"));
    // … and the admin is told whose configs changed
    let told: Vec<(String, String)> = app
        .db
        .rows("SELECT sid,args FROM events ORDER BY sid", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    let own = json!({ "what": "own_address" }).to_string();
    assert_eq!(told.len(), 3, "{:?}", told);
    assert_eq!(told.iter().filter(|x| x.1 == own).count(), 2);
    assert!(told.contains(&("local".into(), own.clone())) && told.contains(&(live.clone(), own)));
    assert!(app.db.get("exit_geo").contains("n-de") && app.db.get("direct_names").contains("n-de"));
    // the sweep finds nothing more
    assert!(sweep(&app).is_empty());
}

/// An address that another server still answers at is nobody's to take away, though a deleted one had it too
#[test]
fn an_address_still_in_use_stays() {
    let app = crate::test_app();
    let old = crate::util::rand_token(8);
    let shared = "shared.example.org";
    let s = |id: &str| TServer {
        id: id.into(),
        name: id.into(),
        addr: shared.into(),
        ..Default::default()
    };
    agent(&app, s(&old));
    agent(&app, s("new"));
    node(&app, "n-de", "DE", "https://192.0.2.7:2096", shared);
    let gone = Gone::of(&app, &old);
    crate::agents::delete_server(&app, &old).unwrap();
    forget_server(&app, &gone);
    assert_eq!(endpoint(&app, "n-de").0, shared);
    // now the last one that had it goes
    let gone = Gone::of(&app, "new");
    crate::agents::delete_server(&app, "new").unwrap();
    forget_server(&app, &gone);
    assert_eq!(endpoint(&app, "n-de").0, "192.0.2.7");
}

/// The list of servers cannot be read (a damaged setting): that is not «no servers», nothing is removed
#[test]
fn a_list_that_cannot_be_read_removes_nothing() {
    let app = crate::test_app();
    agent(
        &app,
        TServer {
            id: "s1".into(),
            name: "S1".into(),
            ..Default::default()
        },
    );
    crate::access::set_agent_off(&app, "s1", "xray", true).unwrap();
    app.db.set("xray_prev_s1", "{}");
    app.db.set("exit_geo", r#"{"srv:s1":{"cc":"IR"}}"#);
    let good = app.db.get("tun_servers");
    app.db.set("tun_servers", &good[..good.len() - 5]);
    assert!(sweep(&app).is_empty());
    assert!(app.db.get("exit_geo").contains("srv:s1"));
    assert_eq!(app.db.keys_with("xray_prev_"), ["xray_prev_s1"]);
    app.db.set("tun_servers", &good);
    assert_eq!(sweep(&app), Vec::<String>::new());
    assert!(!crate::access::agent_off(&app, "s1").is_empty());
}

/// Pins and signing state: only of nodes that are gone, and never of one that may be joining right now
#[test]
fn the_pins_of_gone_nodes_go() {
    let app = crate::test_app();
    node(&app, "n1", "N1", "https://192.0.2.1:2096", "");
    let dir = std::path::PathBuf::from(app.data_dir()).join("nodepins");
    std::fs::create_dir_all(&dir).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 86400);
    for (key, age) in [
        ("n1", true),
        ("https://192.0.2.1:2096", true),
        ("n-gone", true),
        ("join-new", false),
    ] {
        let f = std::fs::File::create(app.node_pin_file(key)).unwrap();
        if age {
            f.set_modified(old).unwrap();
        }
    }
    app.db.set("node_sig", r#"{"n1":{},"n-gone":{}}"#);
    sweep(&app);
    let there = |k: &str| app.node_pin_file(k).exists();
    assert!(there("n1") && there("https://192.0.2.1:2096") && there("join-new"));
    assert!(!there("n-gone"));
    let sig = app.db.get("node_sig");
    assert!(sig.contains("\"n1\"") && !sig.contains("n-gone"), "{}", sig);
}

#[test]
fn a_sweep_leaves_nothing_of_a_gone_server() {
    let app = crate::test_app();
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online,endpoint_mode) VALUES('live','Live','a','','t',1,'panel')", &[]).unwrap();
    app.db.exec("INSERT INTO users(username,code,nodes) VALUES('u1','c1','node-dead,live'),('u2','c2','node-dead')", &[]).unwrap();
    crate::cores::all_off(&app, "node-dead");
    app.db.set("exit_geo", r#"{"node-dead":{"cc":"DE"},"live":{"cc":"TR"},"srv:gone":{"cc":"IR"},"local":{"cc":"FI"}}"#);
    let gone = sweep(&app);
    assert!(!gone.is_empty());
    for k in ["core_off", "exit_geo"] {
        assert!(
            !app.db.get(k).contains("node-dead"),
            "{} still names the gone node",
            k
        );
    }
    assert!(!app.db.get("exit_geo").contains("srv:gone"));
    assert!(app.db.get("exit_geo").contains("live") && app.db.get("exit_geo").contains("local"));
    let users = app.db.users();
    assert_eq!(
        users.iter().find(|u| u.username == "u1").unwrap().nodes,
        "live"
    );
    assert_eq!(
        users.iter().find(|u| u.username == "u2").unwrap().nodes,
        "local"
    );
    // a second sweep finds nothing
    assert!(sweep(&app).is_empty());
    // the agent switches, the counters and the notes named after a gone server go
    crate::access::set_agent_off(&app, "gone-agent", "xray", true).unwrap();
    for k in [
        "xray_prev_gone-agent",
        "xray_ibprev_gone-agent",
        "fw_guard_note_gone-agent",
        "xray_prev_local",
    ] {
        app.db.set(k, "x");
    }
    app.db
        .set("after_limit", r#"{"1":{"last":5,"src":{"Dead · hy2":7,"Dead2 · wg":3}},"2":{"last":5,"src":{"Dead · awg":1}}}"#);
    assert!(!sweep(&app).is_empty());
    assert!(crate::access::agent_off(&app, "gone-agent").is_empty());
    assert_eq!(app.db.keys_with("xray_prev_"), vec!["xray_prev_local"]);
    assert!(app.db.keys_with("xray_ibprev_").is_empty());
    assert!(app.db.keys_with("fw_guard_note_").is_empty());
    forget_server(
        &app,
        &Gone {
            agent: "gone".into(),
            names: vec!["Dead".into()],
            ..Default::default()
        },
    );
    assert_eq!(
        app.db.get("after_limit"),
        r#"{"1":{"last":5,"src":{"Dead2 · wg":3}}}"#
    );
}
