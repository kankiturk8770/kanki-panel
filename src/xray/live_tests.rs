//! Tests of `live`
use super::*;

fn base() -> Value {
    json!({ "log": {"loglevel": "warning"}, "inbounds": [
            { "tag": "vless-1", "protocol": "vless", "port": 443, "settings": { "clients": [{ "id": "a", "email": "u7" }, { "id": "b", "email": "u8" }], "decryption": "none" } },
            { "tag": "ss-1", "protocol": "shadowsocks", "port": 8388, "settings": { "method": "m", "password": "k", "clients": [{ "password": "p", "email": "u7" }] } }
        ], "outbounds": [{ "tag": "direct", "protocol": "freedom" }, { "tag": "block", "protocol": "blackhole" }],
        "routing": { "domainStrategy": "AsIs", "rules": [{ "type": "field", "ip": ["127.0.0.0/8"], "outboundTag": "block" }] } })
}

/// The bug of 3.72–4.2: these are Xray's real answers. An add that put nobody in ended with 0 and passed for done.
#[test]
fn an_answer_that_changed_nobody_is_not_a_success() {
    let none = "processing inbound: in-a\nfailed to build config: infra/conf: Listen on AnyIP but no Port(s) set in InboundDetour.\nAdded 0 user(s) in total.\n";
    assert_eq!(counted(none, "Added"), Some(0));
    assert!(refusal(none).contains("no Port(s) set"));
    let two = "processing inbound: in-a\nadd user: u2\nresult: ok\nprocessing inbound: in-b\nadd user: u2\nresult: ok\nAdded 2 user(s) in total.\n";
    assert_eq!(counted(two, "Added"), Some(2));
    assert_eq!(counted("failed to dial 127.0.0.1:10085", "Added"), None);
    // removals: not there is fine, no such inbound or no answer is not
    let gone = "remove user: u2\nremove user: u99\nrpc error: code = Unknown desc = proxy/vless: User u99 not found.\nRemoved 1 user(s) in total.\n";
    assert!(removed_all(true, gone, 2) && !removed_all(true, gone, 3));
    let ss = "remove user: u99\nrpc error: code = Unknown desc = proxy/shadowsocks_2022: user u99 not found\nRemoved 0 user(s) in total.\n";
    assert!(removed_all(true, ss, 1));
    let no_inbound = "remove user: u2\nrpc error: code = Unknown desc = app/proxyman/command: failed to get handler: in-x > app/proxyman/inbound: handler not found: in-x\nRemoved 0 user(s) in total.\n";
    assert!(!removed_all(true, no_inbound, 1));
    assert!(!removed_all(false, "failed to dial 127.0.0.1:10085", 1));
}

#[test]
fn an_add_carries_the_whole_inbound_and_only_the_new_users() {
    let c = base();
    let (ibs, names) = add_request(&c, &|_, e| e == "u7");
    assert_eq!(ibs.len(), 2);
    // Xray cannot build an inbound without these
    assert_eq!(
        (ibs[0]["port"].as_u64(), ibs[1]["port"].as_u64()),
        (Some(443), Some(8388))
    );
    assert_eq!(
        (
            ibs[0]["settings"]["decryption"].as_str(),
            ibs[1]["settings"]["method"].as_str()
        ),
        (Some("none"), Some("m"))
    );
    assert_eq!(
        ibs[0]["settings"]["clients"],
        json!([{ "id": "a", "email": "u7" }])
    );
    assert_eq!(names["vless-1"], vec!["u7"]);
    assert!(add_request(&c, &|_, _| false).0.is_empty());
    assert!(add_request(&Value::Null, &|_, _| true).0.is_empty());
}

#[test]
fn users_come_and_go_without_a_restart() {
    let (a, mut b) = (base(), base());
    // u7 gone, u9 new, u8 with a new key
    b["inbounds"][0]["settings"]["clients"] =
        json!([{ "id": "c", "email": "u8" }, { "id": "d", "email": "u9" }]);
    b["inbounds"][1]["settings"]["clients"] = json!([]);
    let p = plan(&a, &b).unwrap();
    assert_eq!(
        p.gone,
        vec![("vless-1", "u7"), ("vless-1", "u8"), ("ss-1", "u7")]
    );
    assert_eq!(p.new, vec![("vless-1", "u8"), ("vless-1", "u9")]);
    assert!(p.drop_in.is_empty() && p.add_in.is_empty() && !p.rules);
    // nothing changed: nothing to do
    assert_eq!(plan(&a, &a), Some(Plan::default()));
}

/// 4.3: an inbound that is added, changed or removed no longer restarts Xray for everyone on the others
#[test]
fn inbounds_outbounds_and_rules_change_live_the_rest_needs_a_restart() {
    let (a, mut b) = (base(), base());
    b["inbounds"][1]["port"] = json!(8389);
    b["inbounds"].as_array_mut().unwrap().push(
        json!({ "tag": "ws-1", "protocol": "vless", "port": 80, "settings": { "clients": [] } }),
    );
    b["outbounds"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "tag": "warp", "protocol": "wireguard" }));
    b["routing"]["rules"] = json!([]);
    let p = plan(&a, &b).unwrap();
    assert_eq!(p.drop_in, vec!["ss-1"]);
    assert_eq!(
        p.add_in.iter().map(|x| tag_of(x)).collect::<Vec<_>>(),
        vec!["ss-1", "ws-1"]
    );
    assert_eq!(
        p.add_out.iter().map(|x| tag_of(x)).collect::<Vec<_>>(),
        vec!["warp"]
    );
    assert!(p.rules && p.gone.is_empty() && p.new.is_empty() && p.drop_out.is_empty());
    // and back
    let p = plan(&b, &a).unwrap();
    assert_eq!(p.drop_in, vec!["ss-1", "ws-1"]);
    assert_eq!(p.drop_out, vec!["warp"]);
    for (path, v) in [
        ("/log/loglevel", json!("debug")),
        ("/routing/domainStrategy", json!("IPIfNonMatch")),
        ("/outbounds/0/protocol", json!("blackhole")),
        ("/inbounds/0/tag", json!("")),
    ] {
        let mut c = base();
        *c.pointer_mut(path).unwrap() = v;
        assert!(plan(&a, &c).is_none(), "{}", path);
    }
    assert!(plan(&Value::Null, &a).is_none());
}

#[test]
fn what_runs_is_compared_with_what_should() {
    let c = base();
    let has = |tag: &str| -> Result<BTreeSet<String>, String> {
        Ok(if tag == "vless-1" {
            ["u7", "u66"].iter().map(|x| x.to_string()).collect()
        } else {
            BTreeSet::new()
        })
    };
    let off = differences(&c, &HashSet::new(), &has).unwrap();
    assert_eq!(
        off["vless-1"],
        (vec!["u8".to_string()], vec!["u66".to_string()])
    );
    assert_eq!(off["ss-1"], (vec!["u7".to_string()], vec![]));
    // the device limit holds u7 and u8 out: they are not missing, and one that is in is too many
    let off = differences(&c, &[7, 8].into_iter().collect(), &has).unwrap();
    assert_eq!(off["vless-1"].0, Vec::<String>::new());
    assert_eq!(off["vless-1"].1, vec!["u66", "u7"]);
    assert!(!off.contains_key("ss-1"));
    // an API that does not answer is an error, never «nobody is there»
    assert!(differences(&c, &HashSet::new(), &|_| Err("no answer".into())).is_err());
    assert_eq!(
        json_part("2026/12/22 [Warning] x\n{\"users\":[]}"),
        "{\"users\":[]}"
    );
}

/// 4.3: a rule of a revoked user outlived the program that made it (an update of the panel): the user renewed, came
/// back into Xray, and was still blocked by the old rule
#[test]
fn rules_of_an_earlier_run_are_replaced_once() {
    let none = |pid: &str| (vec![], vec![], pid.to_string());
    assert!(rules_due(None, &none("10"), false));
    assert!(!rules_due(Some(&none("10")), &none("10"), false));
    assert!(rules_due(Some(&none("10")), &none("10"), true));
    // Xray restarted: it has the config's own rules, only ours are missing
    assert!(!rules_due(Some(&none("10")), &none("11"), false));
    let one = (vec![], vec!["u7".to_string()], "11".to_string());
    assert!(rules_due(Some(&none("10")), &one, false));
    assert!(rules_due(Some(&one), &none("11"), false));
}

#[test]
fn blocks_stand_in_front_of_the_configs_own_rules() {
    let r = with_blocks(
        &base()["routing"],
        &[(8, "5.6.7.8".to_string())],
        &["u7".to_string()],
    );
    let rules = r["rules"].as_array().unwrap();
    assert_eq!(
        (
            rules[0]["ruleTag"].as_str(),
            rules[0]["user"][0].as_str(),
            rules[0]["outboundTag"].as_str()
        ),
        (Some("krevoked"), Some("u7"), Some("block"))
    );
    assert_eq!(
        (rules[1]["user"][0].as_str(), rules[1]["source"][0].as_str()),
        (Some("u8"), Some("5.6.7.8"))
    );
    assert_eq!(rules[2]["ip"][0], "127.0.0.0/8");
    assert_eq!(r["domainStrategy"], "AsIs");
}
