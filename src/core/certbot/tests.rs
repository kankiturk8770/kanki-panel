use super::*;

/// 4.2.1: the certificate the installer took is renewed by certbot itself, over port 80
#[test]
fn a_certificate_renewed_over_http_keeps_port_80_open() {
    for (conf, want) in [
            ("version = 2.9.0\n[renewalparams]\nauthenticator = standalone\npre_hook = systemctl stop caddy\n", true),
            ("[renewalparams]\nauthenticator = webroot\n[[webroot_map]]\nx.example.com = /var/www\n", true),
            ("[renewalparams]\nauthenticator=nginx\n", true),
            ("[renewalparams]\nauthenticator = dns-cloudflare\n", false),
            ("[renewalparams]\nauthenticator = manual\npre_hook = echo authenticator standalone\n", false),
            ("", false),
        ] {
            assert_eq!(renews_on_80(conf), want, "{:?}", conf);
        }
}

/// A certificate the installer took for a server has no mark of its own: it stayed on a deleted server, and certbot went on
/// renewing a domain that no longer led there. Somebody's own certificate is never one of ours
#[test]
fn a_certificate_the_installer_took_is_known_as_ours() {
    let install = include_str!("../../../install.sh");
    assert!(
        install.contains(&format!("--pre-hook \"{}\"", INSTALLER_HOOK)),
        "install.sh gives certbot another hook"
    );
    for (conf, ours) in [
        ("[renewalparams]\nauthenticator = standalone\npre_hook = systemctl stop caddy 2>/dev/null || true\npost_hook = systemctl start caddy 2>/dev/null || true\n", true),
        ("[renewalparams]\nauthenticator = webroot\nwebroot_path = /var/lib/kanki/acme-webroot,\n", true),
        ("[renewalparams]\nauthenticator = standalone\npre_hook = systemctl stop nginx\n", false),
        ("[renewalparams]\nauthenticator = nginx\n", false),
        ("", false),
    ] {
        assert_eq!(taken_by_kanki(conf), ours, "{:?}", conf);
    }
}

#[test]
fn openssl_end_dates_are_read_and_junk_is_not() {
    assert_eq!(
        parse_end("notAfter=Jan  5 12:00:00 2027 GMT"),
        Some(1_799_150_400)
    );
    assert_eq!(
        parse_end("subject=x\nnotAfter=Feb 29 00:00:00 2000 GMT\n"),
        Some(951_782_400)
    );
    assert_eq!(parse_end("notAfter=Feb 30 00:00:00 2027 GMT"), None);
    assert_eq!(parse_end("notAfter=Foo 5 12:00:00 2027 GMT"), None);
    assert_eq!(parse_end("notAfter=Jan 5 12:00 2027 GMT"), None);
    assert_eq!(parse_end("notAfter=Jan 5 12:00:00 2027 UTC"), None);
    assert_eq!(parse_end("nothing here"), None);
}

#[test]
fn a_name_is_never_an_option() {
    assert!(valid_domain("a-b.example.com"));
    for d in [
        "-d.example.com",
        "--webroot.example.com",
        "a.-x.com",
        "a-.example.com",
        "example",
        "1.2.3.4",
    ] {
        assert!(!valid_domain(d), "{}", d);
    }
}

#[test]
fn listening_sockets_and_loopback() {
    let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 3500007F:0035 00000000:0000 0A 00000000:00000000 00:00000000 00000000   991        0 111 1\n   1: 00000000:01BB 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 222 1\n   2: 0100A8C0:01BB 0200A8C0:D431 01 00000000:00000000 00:00000000 00000000     0        0 333 1\n";
    assert_eq!(
        parse_sockets(tcp, false),
        vec![
            ("111".to_string(), 53, false, true),
            ("222".to_string(), 443, false, false)
        ]
    );
    let tcp6 = "  sl  local_address remote_address st\n   0: 00000000000000000000000000000000:0050 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000 0 0 444 1\n   1: 00000000000000000000000001000000:07E3 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000 0 0 555 1\n";
    assert_eq!(
        parse_sockets(tcp6, false),
        vec![
            ("444".to_string(), 80, false, false),
            ("555".to_string(), 2019, false, true)
        ]
    );
    let udp = "  sl  local_address rem_address   st\n   0: 00000000:01BB 00000000:0000 07 00000000:00000000 00:00000000 00000000 0 0 666 2\n";
    assert_eq!(
        parse_sockets(udp, true),
        vec![("666".to_string(), 443, true, false)]
    );
}

#[test]
fn finds_who_holds_a_port() {
    // this test process listens on a port: found by /proc with its program name (whether it may be
    // stopped depends on where the tests run: a CI runner is itself a systemd service)
    let l = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let v = taken(&[(port, false)], "");
    assert_eq!(v.len(), 1, "{:?}", v);
    assert_eq!((v[0].port, v[0].udp), (port, false));
    let me = std::fs::read_to_string("/proc/self/comm")
        .unwrap()
        .trim()
        .to_string();
    assert_eq!(v[0].prog, me);
    // nothing on a port that no one holds; 127.0.0.1 only does not count
    let lo = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    assert!(taken(&[(lo.local_addr().unwrap().port(), false)], "").is_empty());
}

#[test]
fn sites_a_web_server_serves() {
    let caddy = "{\n  auto_https off\n}\n(common) {\n  header -Server\n}\n# old\ndl.example.net {\n    root * /var/www/dl\n    file_server\n}\nhttps://a.example.com:2053, b.example.com {\n  handle {\n    respond 404\n  }\n}\n";
    assert_eq!(
        caddy_sites(caddy),
        vec![
            "dl.example.net",
            "https://a.example.com:2053",
            "b.example.com"
        ]
    );
    assert_eq!(
        nginx_names(
            "server {\n  listen 80;\n  server_name  x.com www.x.com;\n}\nserver { server_name _; }"
        ),
        vec!["x.com", "www.x.com"]
    );
}

#[test]
fn what_may_be_stopped_for_our_ports() {
    let need = [
        (53, true),
        (53, false),
        (853, false),
        (443, false),
        (80, false),
    ];
    // Caddy on 80 + 443 (also HTTP/3 on udp 443, its admin on 127.0.0.1 is not counted)
    let caddy = [(80, false), (443, false), (443, true)];
    assert_eq!(judge("caddy.service", &caddy, &need), (true, String::new()));
    // the node API on 2096 behind the same Caddy: not touched
    let (free, why) = judge("caddy.service", &[(443, false), (2096, false)], &need);
    assert!(!free && why.contains("2096/tcp"), "{}", why);
    assert!(!judge("kanki-xray.service", &[(443, false)], &need).0);
    assert!(!judge("sshd.service", &[(443, false)], &need).0);
    assert!(!judge("docker.service", &[(80, false)], &need).0);
    assert!(!judge("session-3.scope", &[(80, false)], &need).0);
    assert!(!judge("", &[(80, false)], &need).0);
}

#[test]
fn reads_the_end_date_openssl_prints() {
    assert_eq!(
        parse_end("notAfter=Jan  5 12:00:00 2027 GMT\n"),
        Some(1799150400)
    );
    assert_eq!(
        parse_end("notAfter=Oct 31 06:37:22 2026 GMT"),
        Some(1793428642)
    );
    assert_eq!(parse_end("Could not open file"), None);
}

#[test]
fn challenge_paths_stay_in_the_webroot() {
    assert!(challenge("/.well-known/acme-challenge/../../etc/passwd").is_none());
    assert!(challenge("/.well-known/acme-challenge/").is_none());
    assert!(challenge("/other").is_none());
    assert!(valid_domain("de.example.com") && !valid_domain("1.2.3.4") && !valid_domain("x"));
}

#[test]
fn port80_holders() {
    let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 31337 1 0000000000000000 100 0 0 10 0
   1: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 4242 1 0000000000000000 100 0 0 10 0
   2: 0A00000F:0050 0A000001:C350 01 00000000:00000000 00:00000000 00000000     0        0 5151 1 0000000000000000 20 4 30 10 -1";
    assert_eq!(listen_inodes(tcp, 80), vec!["31337"]);
    assert_eq!(listen_inodes(tcp, 8080), vec!["4242"]);
    assert_eq!(unit_of("0::/system.slice/caddy.service\n"), "caddy.service");
    assert_eq!(
        unit_of("0::/system.slice/docker-0123456789abcdef.scope\n"),
        "docker-0123456789abcdef.scope"
    );
    assert_eq!(
        unit_of("12:pids:/user.slice/user-0.slice/session-3.scope\n"),
        "session-3.scope"
    );
}

#[test]
fn port80_plans() {
    let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<String>>();
    // Caddy and a container: stopped and started again; each hook is one argument, never split by a shell of ours
    let p = Port80 {
        units: vec!["caddy.service".into()],
        containers: vec!["0123456789ab".into()],
        ..Default::default()
    };
    let (how, back) = port80_plan(&p);
    assert_eq!(
        how[2],
        "systemctl stop caddy.service || true; docker stop 0123456789ab || true"
    );
    assert_eq!(
        how[4],
        "systemctl start caddy.service || true; docker start 0123456789ab || true"
    );
    assert_eq!(
        back,
        vec![
            v(&["systemctl", "start", "caddy.service"]),
            v(&["docker", "start", "0123456789ab"])
        ]
    );
    // a name that would be an option or a command is never in a hook
    let p = Port80 {
        units: vec!["--now.service".into(), "a;b.service".into()],
        ..Default::default()
    };
    assert_eq!(port80_plan(&p), (v(&["--standalone"]), vec![]));
    // nothing on port 80
    assert_eq!(
        port80_plan(&Port80::default()),
        (v(&["--standalone"]), vec![])
    );
    assert!(
        !safe("a$(x).service")
            && safe("caddy.service")
            && safe("getty@tty1.service")
            && !safe("-x.service")
            && !safe("")
    );
}

#[test]
fn the_responder_answers_on_both_families_and_drops_slow_clients() {
    use std::io::{Read, Write};
    // a free port on both families
    let port = std::net::TcpListener::bind("[::]:0")
        .or_else(|_| std::net::TcpListener::bind("0.0.0.0:0"))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let r = Responder::on(port).unwrap();
    for a in ["127.0.0.1", "[::1]"] {
        let Ok(mut c) = std::net::TcpStream::connect(format!("{}:{}", a, port)) else {
            continue;
        };
        c.write_all(b"GET /other HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        let mut out = String::new();
        c.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 404"), "{}: {}", a, out);
    }
    // a client that sends a byte now and then is cut off at the deadline, not kept for ever
    let mut slow = std::net::TcpStream::connect(format!("127.0.0.1:{}", port)).unwrap();
    let t = std::time::Instant::now();
    let mut buf = [0u8; 64];
    slow.set_read_timeout(Some(std::time::Duration::from_secs(RESPONDER_SECS + 5)))
        .unwrap();
    for _ in 0..(RESPONDER_SECS * 2) {
        if slow.write_all(b"G").is_err() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(700));
        if t.elapsed().as_secs() > RESPONDER_SECS + 1 {
            break;
        }
    }
    let n = slow.read(&mut buf).unwrap_or(0);
    assert_eq!(n, 0, "a half request got an answer");
    assert!(
        t.elapsed().as_secs() <= RESPONDER_SECS + 3,
        "kept {:?}",
        t.elapsed()
    );
    drop(r);
    // every request is counted out again
    let end = std::time::Instant::now() + std::time::Duration::from_secs(RESPONDER_SECS + 2);
    while BUSY.load(std::sync::atomic::Ordering::Acquire) != 0 && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(BUSY.load(std::sync::atomic::Ordering::Acquire), 0);
    // at most so many at once
    let held: Vec<Busy> = (0..RESPONDER_MAX).map_while(|_| Busy::take()).collect();
    assert_eq!(held.len(), RESPONDER_MAX);
    assert!(Busy::take().is_none());
    drop(held);
    assert!(Busy::take().is_some());
}

/// The subscription relay moved to another domain, or its server was deleted: only the certificates the panel took through
/// a relay for that service are let go of, never the relay's own one now, nor one the agent took on the server itself
#[test]
fn the_certificate_of_a_relay_that_is_gone_is_let_go() {
    let all = || {
        [
            ("old.example.com", vec!["kanki-subsrv", WEBROOT_MARK]),
            ("now.example.com", vec!["kanki-subsrv", WEBROOT_MARK]),
            ("agent.example.com", vec!["kanki-subsrv"]),
            ("xray.example.com", vec!["kanki-xray.service", WEBROOT_MARK]),
            ("../etc", vec!["kanki-subsrv", WEBROOT_MARK]),
        ]
        .into_iter()
        .map(|(d, u)| (d.to_string(), u.into_iter().map(String::from).collect()))
    };
    assert_eq!(
        relayed_left(all(), "kanki-subsrv", " Now.example.com"),
        ["old.example.com"]
    );
    assert_eq!(
        relayed_left(all(), "kanki-subsrv", ""),
        ["old.example.com", "now.example.com"]
    );
}

/// 4.6.3: the certificate of a deleted server's domain goes at once, whether certbot is there or not; the one of another
/// domain is not touched, and a name that is no domain reaches no file
#[test]
fn a_certificate_is_deleted_without_certbot() {
    let root = std::env::temp_dir().join(format!("kanki-le-{}", crate::util::rand_token(8)));
    let put = |f: &str| {
        let f = root.join(f);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, "x").unwrap();
    };
    for d in ["gone.example.com", "stays.example.com"] {
        put(&format!("renewal/{d}.conf"));
        put(&format!("archive/{d}/privkey1.pem"));
        put(&format!("live/{d}/README"));
        std::os::unix::fs::symlink(
            format!("../../archive/{d}/privkey1.pem"),
            root.join(format!("live/{d}/privkey.pem")),
        )
        .unwrap();
    }
    delete_files(&root, "gone.example.com").unwrap();
    // asked again: nothing is there, which is no error
    delete_files(&root, "gone.example.com").unwrap();
    for bad in ["../live", "", "..", "stays.example.com/.."] {
        assert!(delete_files(&root, bad).is_err(), "{bad}");
    }
    let there = |f: &str| root.join(f).exists();
    for f in ["renewal/{}.conf", "archive/{}", "live/{}"] {
        assert!(!there(&f.replace("{}", "gone.example.com")), "{f}");
        assert!(there(&f.replace("{}", "stays.example.com")), "{f}");
    }
    assert!(there("live/stays.example.com/privkey.pem"));
    std::fs::remove_dir_all(&root).unwrap();
}
