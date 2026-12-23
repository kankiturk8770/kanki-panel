use super::*;

#[test]
fn the_guard_keeps_kanki_tunnels_ports_and_only_real_rules() {
    let w = tunnel_wants_of(
        r#"{"want":["443/tcp","51820/udp","22/tcp; rm -rf /","0/tcp","x/udp"],"opened":[]}"#,
    );
    assert_eq!(w.into_iter().collect::<Vec<_>>(), ["443/tcp", "51820/udp"]);
    assert!(tunnel_wants_of("not json").is_empty());
    assert!(tunnel_wants_of(r#"{"opened":["443/tcp"]}"#).is_empty());
}

#[test]
fn every_open_rule_says_what_it_is_for() {
    let mut st = State::default();
    st.owners.insert(
        "tunnels".into(),
        ["20000:20002/udp".to_string(), "22/tcp".to_string()]
            .into_iter()
            .collect(),
    );
    st.owners.insert(
        "dns".into(),
        ["53/udp".to_string(), "bad rule".to_string()]
            .into_iter()
            .collect(),
    );
    let l = labeled(&st);
    assert!(
        l["22/tcp"].contains("ssh") && l["22/tcp"].contains("tunnels"),
        "{:?}",
        l
    );
    assert!(l["20000:20002/udp"].contains("tunnels"));
    assert!(l["53/udp"].contains("dns"));
    assert!(!l.contains_key("bad rule"));
    // the guard opens exactly what the table shows
    assert_eq!(needed(&st), l.keys().cloned().collect::<BTreeSet<_>>());
}

#[test]
fn numbered_rules_are_found_highest_first() {
    let st = "Status: active\n\n     To                         Action      From\n     --                         ------      ----\n[ 1] 22/tcp                     ALLOW IN    Anywhere\n[ 2] 51820/udp                  ALLOW IN    Anywhere                   # wg\n[ 3] 51821/udp                  ALLOW IN    Anywhere\n[12] 51820/udp (v6)             ALLOW IN    Anywhere (v6)\n";
    assert_eq!(numbered(st, "51820/udp"), vec![12, 2]);
    assert_eq!(numbered(st, "51821/udp"), vec![3]);
    assert!(numbered(st, "5182/udp").is_empty());
    // an old state without gave_up still reads
    let old: State = serde_json::from_str(r#"{"owners":{},"opened":["51820/udp"]}"#).unwrap();
    assert!(old.gave_up.is_empty() && old.opened.contains("51820/udp"));
}

#[test]
fn only_plain_rules_reach_ufw() {
    for r in ["443/tcp", "53/udp", "4000:4010/udp"] {
        assert!(valid_rule(r), "{}", r);
    }
    for r in [
        "0/tcp",
        "443",
        "443/icmp",
        "4010:4000/udp",
        "1;rm -rf /",
        "443/tcp ",
        "80:80/tcp",
        "65536/tcp",
        "+80/tcp",
    ] {
        assert!(!valid_rule(r), "{}", r);
    }
    assert_eq!(rule(53, true), "53/udp");
}

#[test]
fn a_port_another_owner_needs_stays_open() {
    let mut st = State::default();
    let set = |v: &[&str]| {
        v.iter()
            .map(|s| s.to_string())
            .collect::<BTreeSet<String>>()
    };
    st.owners
        .insert("dns".into(), set(&["53/udp", "443/tcp", "80/tcp"]));
    st.owners.insert("xray".into(), set(&["443/tcp"]));
    let old = st.owners["dns"].clone();
    let mut close = to_close(&st, "dns", &old, &BTreeSet::new());
    close.sort();
    assert_eq!(close, vec!["53/udp".to_string(), "80/tcp".to_string()]);
    // a smaller list closes only what was dropped
    assert_eq!(
        to_close(&st, "dns", &old, &set(&["53/udp", "443/tcp"])),
        vec!["80/tcp".to_string()]
    );
}

#[test]
fn a_broken_state_is_not_read_as_empty() {
    let dir = std::env::temp_dir().join(format!("kanki-fw-test-{}", crate::util::rand_token(8)));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("fw.json");
    let f = f.to_str().unwrap();
    assert_eq!(read_state(f), Ok(None));
    assert!(write_atomic(f, r#"{"owners":{"dns":["53/udp"]}}"#));
    assert_eq!(read_state(f).unwrap().unwrap().owners["dns"].len(), 1);
    std::fs::write(f, "{\"owners\":{\"dns\":[").unwrap();
    assert_eq!(read_state(f), Err(()));
    std::fs::write(f, "").unwrap();
    assert_eq!(read_state(f), Err(()));
    // no temp file is left behind
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn only_kanki_ranges_are_closed_by_themselves() {
    for r in [
        "51828/udp",
        "4002/udp",
        "40533/udp",
        "24314/udp",
        "8447/udp",
        "30001/udp",
        // users' own UDP flows an older version opened as services
        "33427/udp",
        "38478/udp",
    ] {
        assert!(kanki_range(r), "{}", r);
    }
    for r in [
        "80/tcp", "8770/tcp", "8443/tcp", "22/tcp", "443/tcp", "5000/udp", "x/udp",
    ] {
        assert!(!kanki_range(r), "{}", r);
    }
}

/// Nothing stays open for ever: a port Kanki opened closes once nothing used it for a while; with the guard on every
/// unused one does, and a port that is used again starts over
#[test]
fn unused_ports_are_closed_after_a_while() {
    let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<String>>();
    let mut st = State::default();
    st.opened.insert("8443/tcp".into());
    let unused = v(&["8443/tcp", "33427/udp", "8080/tcp"]);
    assert!(due(&mut st, &unused, 1000).is_empty(), "closed at once");
    assert!(due(&mut st, &unused, 1000 + IDLE_SECS - 1).is_empty());
    // the admin's own rule (8080) is only reported while the guard is off
    assert_eq!(
        due(&mut st, &unused, 1000 + IDLE_SECS),
        v(&["8443/tcp", "33427/udp"])
    );
    st.guard.on = true;
    assert_eq!(due(&mut st, &unused, 1000 + IDLE_SECS), unused);
    // used in between: the wait starts again
    assert!(due(&mut st, &v(&["8080/tcp"]), 2000).len() == 1);
    assert_eq!(due(&mut st, &unused, 2100), v(&["8080/tcp"]));
    // one ufw would not close is left alone for a day
    st.gave_up.insert("8080/tcp".into(), 2100);
    assert!(!due(&mut st, &unused, 2200).contains(&"8080/tcp".to_string()));
}

#[test]
fn a_rule_is_used_by_an_owner_or_a_program_inside_it() {
    let live: HashSet<(u16, bool)> = [(4005, true), (443, false)].into();
    let need = [(20000, 20010, false)];
    assert!(used("4000:4010/udp", &need, &live) && !used("4000:4010/tcp", &need, &live));
    assert!(used("443/tcp", &need, &live) && !used("443/udp", &need, &live));
    assert!(used("20005/tcp", &need, &live) && !used("20011/tcp", &need, &live));
}

#[test]
fn a_port_has_one_reason() {
    for (prog, unit, want) in [
        ("hysteria", "hysteria-server.service", "hy2"),
        ("xray", "kanki-xray.service", "xray"),
        ("kanki-tunnel", "kanki-tunnel-agent.service", "tunnel"),
        ("sshd", "ssh.socket", "ssh"),
        ("caddy", "", "web"),
        ("nginx", "nginx.service", "nginx"),
    ] {
        assert_eq!(reason(prog, unit), want);
    }
}

#[test]
fn sshd_ports_are_read_as_sshd_reads_them() {
    for (l, want) in [
        ("Port 2222", Some(2222)),
        ("port=2200", Some(2200)),
        ("  PORT\t 2201   # moved", Some(2201)),
        ("Port = 2202", Some(2202)),
        ("#Port 22", None),
        ("Port 0", None),
        ("Port 70000", None),
        ("PortForwarding yes", None),
        ("ListenAddress 1.2.3.4:2203", Some(2203)),
        ("listenaddress [::]:2204", Some(2204)),
        ("ListenAddress 0.0.0.0", None),
        ("ListenAddress fe80::1", None),
        ("ListenAddress ::", None),
        ("port 2205", Some(2205)),
    ] {
        assert_eq!(sshd_port(l), want, "{:?}", l);
    }
    // a socket activated sshd (ssh.socket): `systemctl show --property=Listen --value`
    for (l, want) in [
        ("[::]:2222 (Stream)", Some(2222)),
        ("0.0.0.0:22 (Stream)", Some(22)),
        ("2223 (Stream)", Some(2223)),
        ("", None),
        ("/run/x.sock (Stream)", None),
    ] {
        assert_eq!(socket_port(l), want, "{:?}", l);
    }
    assert_eq!(
        conf_listen_port("[Interface]\nListenPort = 51820 # moved\n"),
        Some(51820)
    );
    assert_eq!(
        conf_listen_port("# ListenPort = 1\nListenPort=51821\n"),
        Some(51821)
    );
    assert!(is_active("Status: active\n") && !is_active("Status: inactive\n") && !is_active(""));
}

#[test]
fn a_rule_from_one_source_is_not_deleted_as_the_open_one() {
    let st = "[ 1] 51820/udp                  ALLOW IN    1.2.3.4\n[ 2] 51820/udp                  ALLOW IN    Anywhere\n[ 3] 51820/udp                  DENY IN     Anywhere\n";
    assert_eq!(numbered(st, "51820/udp"), vec![2]);
    // a TCP rule in a core's numbers was not opened by Kanki
    assert!(!kanki_range("51820/tcp") && kanki_range("51820/udp"));
}

#[test]
fn ssh_is_never_closed() {
    let ssh: BTreeSet<u16> = [22, 2222].into_iter().collect();
    assert!(protected("22/tcp", &ssh) && protected("2222/tcp", &ssh));
    assert!(
        !protected("22/udp", &ssh)
            && !protected("443/tcp", &ssh)
            && !protected("2000:3000/tcp", &ssh)
    );
}

#[test]
fn the_policies_before_the_guard_are_read_for_the_roll_back() {
    let f = "# comment\nIPV6=yes\nDEFAULT_INPUT_POLICY=\"ACCEPT\"\nDEFAULT_OUTPUT_POLICY=\"ACCEPT\"\nDEFAULT_FORWARD_POLICY=\"DROP\"\nDEFAULT_APPLICATION_POLICY=\"SKIP\"\n";
    let p = policies_of(f).unwrap();
    assert_eq!(
        (p.incoming.as_str(), p.outgoing.as_str(), p.routed.as_str()),
        ("allow", "allow", "deny")
    );
    // the last line wins (as the shell that reads the file does), REJECT is kept
    assert_eq!(
        policies_of(&format!("{}DEFAULT_INPUT_POLICY=REJECT\n", f))
            .unwrap()
            .incoming,
        "reject"
    );
    // not known: the guard is not turned on (it could not be undone)
    assert!(policies_of("DEFAULT_INPUT_POLICY=\"DROP\"\n").is_err());
    assert!(policies_of(&f.replace("\"DROP\"", "\"QUEUE\"")).is_err());
    // an old fw.json without them still reads
    let old: State = serde_json::from_str(r#"{"guard":{"on":true,"by_kanki":true}}"#).unwrap();
    assert!(old.prior.is_none() && old.guard.on);
}

#[test]
fn rules_read_from_ufw_status() {
    let st = "Status: active\n\nTo                         Action      From\n--                         ------      ----\n22/tcp                     ALLOW       Anywhere\n443/tcp                    ALLOW       Anywhere\n8443/tcp                   ALLOW       1.2.3.4\n4000:4010/udp              ALLOW       Anywhere\n53                         ALLOW       Anywhere\n2053/tcp                   DENY        Anywhere\n443/tcp (v6)               ALLOW       Anywhere (v6)\n9000/udp (v6)              ALLOW       Anywhere (v6)\n";
    let all: Vec<String> = status_rules(st).into_iter().collect();
    assert_eq!(all, vec!["22/tcp", "4000:4010/udp", "443/tcp", "9000/udp"]);
    // what the panel does not manage is shown, not hidden
    assert_eq!(
        manual_rules(st),
        [
            "8443/tcp ALLOW 1.2.3.4",
            "53 ALLOW Anywhere",
            "2053/tcp DENY Anywhere"
        ]
    );
}
