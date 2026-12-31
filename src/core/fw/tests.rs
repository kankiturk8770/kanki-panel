use super::*;

thread_local! {
    /// The ufw of this test thread: the ports open in it, and what it was told to change. None = the real one
    static UFW: std::cell::RefCell<Option<(BTreeSet<String>, Vec<String>)>> = const { std::cell::RefCell::new(None) };
}

/// What this thread's ufw answers (`ufw::ufw`; None = there is none, the real one is asked)
pub(super) fn fake_ufw(args: &[&str]) -> Option<(bool, String)> {
    UFW.with(|u| {
        let mut u = u.borrow_mut();
        let (open, told) = u.as_mut()?;
        if args != ["status"] && args != ["version"] {
            told.push(args.join(" "));
        }
        match args {
            ["allow", r] => {
                open.insert(r.to_string());
            }
            ["--force", "delete", "allow", r] => {
                open.remove(*r);
            }
            ["status"] => {
                let list = open.iter().map(|r| format!("{r}  ALLOW  Anywhere\n"));
                let list = list.collect::<String>();
                return Some((true, format!("Status: active\n--  --  --\n{list}")));
            }
            _ => {}
        }
        Some((true, String::new()))
    })
}

#[test]
fn the_guard_keeps_kanki_tunnels_ports_and_only_real_rules() {
    let w = tunnel_wants_of(
        r#"{"want":["443/tcp","51820/udp","22/tcp; rm -rf /","0/tcp","x/udp"],"opened":[]}"#,
    );
    let names = |w: BTreeSet<String>| w.into_iter().collect::<Vec<_>>();
    assert_eq!(w.map(names), Ok(vec!["443/tcp".into(), "51820/udp".into()]));
    assert!(tunnel_wants_of("not json").is_err());
    assert_eq!(
        tunnel_wants_of(r#"{"opened":["443/tcp"]}"#),
        Ok(BTreeSet::new())
    );
    // its programs are Kanki's, also when their unit is not known
    assert!(ours("kanki-tunnel", "") && ours("x", "kanki-tunnel-agent.service"));
    assert!(!ours("nginx", "nginx.service"));
}

/// Without the lock of the state nothing is read, written or told to ufw: another Kanki program may be at work on the same
/// file, and its change was written over. What was asked for is done once the lock can be had, the newest first
#[test]
fn without_its_lock_the_firewall_is_left_alone() {
    let dir = std::env::temp_dir().join(format!("kanki-fw-test-{}", crate::util::rand_token(8)));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("fw.json").to_string_lossy().to_string();
    TEST_STATE.with(|s| *s.borrow_mut() = f.clone());
    let rules = |r: &[&str]| r.iter().map(|r| r.to_string()).collect::<BTreeSet<_>>();
    let open = rules(&["8553/udp", "7000/tcp", "22/tcp"]);
    UFW.with(|u| *u.borrow_mut() = Some((open.clone(), vec![])));
    let ufw = || UFW.with(|u| u.borrow().clone()).unwrap();
    let before =
        r#"{"owners":{"dns-t":["8553/udp"]},"guard":{"note":"rolled back"},"opened":["8553/udp"]}"#;
    std::fs::write(&f, before).unwrap();
    // a folder stands where the lock belongs: nobody can open it, not even root
    let lock = format!("{}.lock", f);
    std::fs::create_dir(&lock).unwrap();
    assert!(file_lock().is_none());

    sync("xray-t", rules(&["8443/tcp"]));
    sync("xray-t", rules(&["9443/tcp"]));
    close("dns-t");
    close_unused(&["7000/tcp".to_string()]);
    guard_reset_note();
    for want in [Some(true), Some(false), None] {
        let g = guard_tick(want, true);
        assert!(!g.on && g.note.contains("cannot be locked"), "{:?}", g);
    }
    // (another try finds the same)
    again();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), before);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "no new file");
    let owners = BTreeMap::from([
        ("dns-t".to_string(), rules(&[])),
        ("xray-t".to_string(), rules(&["9443/tcp"])),
    ]);
    let waiting = left::Left {
        owners,
        close: rules(&["7000/tcp"]),
        guard_anew: true,
    };
    assert_eq!(*left(), waiting);
    assert_eq!(ufw(), (open, vec![]), "ufw is told nothing");

    // the lock can be had again
    std::fs::remove_dir(&lock).unwrap();
    again();
    let st = load();
    assert_eq!(
        st.owners,
        BTreeMap::from([("xray-t".to_string(), rules(&["9443/tcp"]))])
    );
    assert_eq!(st.guard.note, "");
    assert_eq!(ufw().0, rules(&["9443/tcp", "22/tcp"]));
    assert_eq!(*left(), left::Left::default());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A state of the tunnels that does not read is not «no tunnels»: its last good copy counts, and without one nobody knows
#[test]
fn a_damaged_tunnel_state_closes_nothing() {
    let dir = std::env::temp_dir().join(format!("kanki-fw-test-{}", crate::util::rand_token(8)));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("fw.json").to_string_lossy().to_string();
    let bak = format!("{}.bak", f);
    let good = r#"{"want":["8443/tcp"]}"#;
    let one = Some(BTreeSet::from(["8443/tcp".to_string()]));
    assert_eq!(tunnel_ports(&f), Some(BTreeSet::new()), "no tunnels here");
    std::fs::write(&f, good).unwrap();
    assert_eq!(tunnel_ports(&f), one);
    for broken in ["", r#"{"want":["8443/"#] {
        std::fs::write(&f, broken).unwrap();
        crate::sys::remove(std::path::Path::new(&bak));
        assert_eq!(tunnel_ports(&f), None);
        std::fs::write(&bak, broken).unwrap();
        assert_eq!(tunnel_ports(&f), None);
        std::fs::write(&bak, good).unwrap();
        assert_eq!(tunnel_ports(&f), one);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// While the tunnel's agent works on its ports nobody knows them, and nobody waits for it; whoever knows them keeps the
/// agent from changing them
#[test]
fn the_tunnels_ports_are_read_under_their_agents_lock() {
    let dir = std::env::temp_dir().join(format!("kanki-fw-test-{}", crate::util::rand_token(8)));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("fw.json").to_string_lossy().to_string();
    let lock = format!("{}.lock", f);
    let ports = || tunnel_wants_at(&f).map(|(w, _)| w);
    std::fs::write(&f, r#"{"want":["8443/tcp"]}"#).unwrap();
    let one = Some(BTreeSet::from(["8443/tcp".to_string()]));
    let (w, held) = tunnel_wants_at(&f).unwrap();
    assert_eq!(Some(w), one);
    assert!(held.is_none(), "an agent from before 4.3.1 has no lock");

    let agent = crate::util::ExLock::take(&lock).unwrap();
    assert_eq!(ports(), None);
    assert_eq!(tunnel_ports(&f), one, "a look without the lock");
    drop(agent);
    assert_eq!(ports(), one);

    let (_, held) = tunnel_wants_at(&f).unwrap();
    assert!(held.is_some());
    let file = std::fs::File::open(&lock).unwrap();
    // what the agent does, without waiting for it
    let agent_can = || {
        use std::os::unix::io::AsRawFd;
        // SAFETY: the descriptor belongs to `file`, which lives as long as this closure
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
    };
    assert!(!agent_can(), "its ports are in use here");
    assert_eq!(ports(), one, "two may look at once");
    drop(held);
    assert!(agent_can());
    drop(file);

    // a lock that cannot be opened is no permission either
    std::fs::remove_file(&lock).unwrap();
    std::os::unix::fs::symlink(&lock, &lock).unwrap();
    assert_eq!(ports(), None);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The tunnels' ports are the ones handed over, never read a second time: that read can fail while the first did not
#[test]
fn a_port_counts_as_the_tunnels_only_from_the_one_read() {
    let st = State::default();
    let tunnels = BTreeSet::from(["24511/tcp".to_string(), "24512/udp".to_string()]);
    let l = labeled_with(&st, &tunnels, &[], &BTreeSet::new());
    for r in &tunnels {
        assert_eq!(l[r], BTreeSet::from(["tunnel".to_string()]), "{}", r);
        assert!(needed_with(&st, &tunnels).contains(r));
    }
    let nobody = BTreeSet::new();
    let l = labeled_with(&st, &nobody, &[], &BTreeSet::new());
    assert!(!l.values().any(|w| w.contains("tunnel")), "{:?}", l);

    let status = "Status: active\n\nTo                         Action      From\n--                         ------      ----\n24511/tcp                  ALLOW       Anywhere\n24512/udp                  ALLOW       Anywhere\n24513/udp                  ALLOW       Anywhere\n";
    assert_eq!(unused_with(status, &st, &tunnels), ["24513/udp"]);
    assert_eq!(unused_with(status, &st, &nobody).len(), 3);
}

/// What a NAT rule leads elsewhere is in use, ranges too: Hysteria2's hopping was closed as unused or never counted
#[test]
fn nat_rules_name_the_ports_and_the_ranges_they_use() {
    let nat = "-P PREROUTING ACCEPT
-N KANKI-HOP
-N KFWD-PRE
-A PREROUTING -j KFWD-PRE
-A PREROUTING -p udp -m addrtype --dst-type LOCAL -m udp --dport 4000 -j DNAT --to-destination 10.88.1.1:51820
-A PREROUTING ! -i docker0 -p tcp -m tcp ! --dport 81 -j DOCKER
-A PREROUTING -p udp -j KANKI-HOP
-A KANKI-HOP -p udp -m udp --dport 20000:50000 -j REDIRECT --to-ports 8443
-A KFWD-PRE -p udp -m multiport --dports 21000,22000:22010 -j DNAT --to-destination 10.89.0.2
-A POSTROUTING -s 10.66.0.0/16 -p tcp -j MASQUERADE --to-ports 1024-2048
";
    let all: Vec<String> = nat_ports(nat, "").into_iter().collect();
    assert_eq!(
        all,
        [
            "1024:2048/tcp",
            "20000:50000/udp",
            "21000/udp",
            "22000:22010/udp",
            "4000/udp",
            "8443/udp"
        ]
    );
    let others = nat_ports(nat, "KANKI-HOP");
    assert!(!others.contains("20000:50000/udp") && !others.contains("8443/udp"));
    assert!(others.contains("4000/udp") && others.contains("22000:22010/udp"));
    // an open rule in it is used; the guard does not open the range itself: ufw sees the port the packets go to
    let need: Vec<(u16, u16, bool)> = all.iter().filter_map(|r| span(r)).collect();
    assert!(used("20000:50000/udp", &need, &HashSet::new()));
    let l = labeled_with(
        &State::default(),
        &BTreeSet::new(),
        &[],
        &nat_ports(nat, ""),
    );
    assert!(l.contains_key("4000/udp") && l.contains_key("8443/udp"));
    assert!(!l.contains_key("20000:50000/udp") && !l.contains_key("22000:22010/udp"));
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
    let l = labeled(&st, &BTreeSet::new());
    assert!(
        l["22/tcp"].contains("ssh") && l["22/tcp"].contains("tunnels"),
        "{:?}",
        l
    );
    assert!(l["20000:20002/udp"].contains("tunnels"));
    assert!(l["53/udp"].contains("dns"));
    assert!(!l.contains_key("bad rule"));
    // the guard opens exactly what the table shows
    assert_eq!(
        needed_with(&st, &BTreeSet::new()),
        l.keys().cloned().collect::<BTreeSet<_>>()
    );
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
    let mut close = to_close(&st, "dns", &old, &BTreeSet::new(), &BTreeSet::new());
    close.sort();
    assert_eq!(close, vec!["53/udp".to_string(), "80/tcp".to_string()]);
    // a smaller list closes only what was dropped
    assert_eq!(
        to_close(
            &st,
            "dns",
            &old,
            &set(&["53/udp", "443/tcp"]),
            &BTreeSet::new()
        ),
        vec!["80/tcp".to_string()]
    );
    // a tunnel of kanki-tunnel's agent here takes one of them (it opened nothing: the port was open)
    assert_eq!(
        to_close(
            &st,
            "dns",
            &old,
            &BTreeSet::new(),
            &set(&["80/tcp", "9/udp"])
        ),
        vec!["53/udp".to_string()]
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
