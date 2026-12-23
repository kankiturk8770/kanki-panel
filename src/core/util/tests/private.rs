use super::*;

/// 3.85: programs run without a shell (an argument is never read as shell code) and are killed at their limit
#[test]
fn commands_get_their_arguments_whole_and_stop_at_their_limit() {
    let w = "a'b; echo pwned $(id) `x`";
    let (ok, out) = run_cmd("printf", &["%s", w], &[], std::time::Duration::from_secs(5)).unwrap();
    assert!(ok);
    assert_eq!(out, w);
    let (ok, out) = run_cmd(
        "sh",
        &["-c", "printf %s \"$K\"; exit 3"],
        &[("K", "v1")],
        std::time::Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!((ok, out.as_str()), (false, "v1"));
    let t = std::time::Instant::now();
    let e = run_cmd("sleep", &["30"], &[], std::time::Duration::from_millis(300)).unwrap_err();
    assert!(e.contains("did not finish"), "{}", e);
    assert!(t.elapsed() < std::time::Duration::from_secs(5));
    assert!(run_cmd(
        "/nonexistent/program",
        &[],
        &[],
        std::time::Duration::from_secs(1)
    )
    .is_err());
    // a big output does not block the program on a full pipe
    let (ok, out) = run_cmd(
        "sh",
        &["-c", "head -c 300000 /dev/zero | tr '\\0' x"],
        &[],
        std::time::Duration::from_secs(10),
    )
    .unwrap();
    assert!(ok && out.len() == 300000);
}

#[test]
fn passwords_of_every_era_open_and_old_ones_are_rewritten() {
    let new = hash_password("correct horse battery");
    assert!(
        new.starts_with("pbkdf2$600000$")
            && check_password(&new, "correct horse battery")
            && !check_password(&new, "wrong")
    );
    assert!(!needs_rehash(&new));
    // a 3.13 – 3.67 hash (120 000 rounds, RFC 8018 PBKDF2-HMAC-SHA256): still opens, is rewritten
    let mut out = [0u8; 32];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        std::num::NonZeroU32::new(120_000).unwrap(),
        b"saltsaltsaltsalt",
        b"old-pass",
        &mut out,
    );
    let old = format!("pbkdf2$120000$saltsaltsaltsalt${}", hex::encode(out));
    assert!(check_password(&old, "old-pass") && needs_rehash(&old));
    // the salted SHA-256 before that: opens once, then rewritten
    let legacy = format!("abc${}", sha256_hex("abcold-pass"));
    assert!(check_password(&legacy, "old-pass") && needs_rehash(&legacy));
    // a weakened stored hash (few rounds) never opens
    let mut weak = [0u8; 32];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        std::num::NonZeroU32::new(1).unwrap(),
        b"s",
        b"p",
        &mut weak,
    );
    assert!(!check_password(
        &format!("pbkdf2$1$s${}", hex::encode(weak)),
        "p"
    ));
}

#[test]
fn log_lines_lose_their_secrets() {
    let wg = "aGVsbG8gd29ybGQgdGhpcyBpcyBhIHdpcmVndWFyZCE=";
    let l = format!(
            "sub kanki-12-4821930012345678901 GET /api/config/3/wg?sub=kanki-3-abcdef12&node=x bot 123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw key {} Authorization: Bearer abc.def hex 0123456789abcdef0123456789abcdef pass=hunter22 mine s3cretValue99",
            wg
        );
    let r = redact(&l, &["s3cretValue99".to_string()]);
    for leak in [
        "4821930012345678901",
        "abcdef12",
        "AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw",
        wg,
        "abc.def",
        "0123456789abcdef0123456789abcdef",
        "hunter22",
        "s3cretValue99",
    ] {
        assert!(!r.contains(leak), "{} in {}", leak, r);
    }
    assert!(
        r.contains("kanki-12-[secret]") && r.contains("node=x") && r.contains("123456789:[secret]"),
        "{}",
        r
    );
    // an ordinary line stays as it is
    let plain = "firewall: closed unused 51820/udp (no longer used by wg) at 2026-11-27 12:00";
    assert_eq!(redact(plain, &[]), plain);
}

#[test]
fn only_public_addresses_pass_the_ssrf_guard() {
    for a in [
        "127.0.0.1",
        "10.0.0.1",
        "172.16.5.5",
        "192.168.0.1",
        "169.254.169.254",
        "100.64.1.1",
        "0.0.0.0",
        "::1",
        "fd00::1",
        "fe80::1",
        "::ffff:127.0.0.1",
        "224.0.0.1",
        "255.255.255.255",
    ] {
        assert!(!public_ip(a.parse().unwrap()), "{}", a);
    }
    for a in ["1.1.1.1", "8.8.8.8", "172.32.0.1", "2606:4700:4700::1111"] {
        assert!(public_ip(a.parse().unwrap()), "{}", a);
    }
    // NAT64 reaches the metadata address, IPv4-translated and site-local are not the internet
    for a in [
        "64:ff9b::a9fe:a9fe",
        "64:ff9b::808:808",
        "::ffff:0:7f00:1",
        "fec0::1",
        "feff::1",
    ] {
        assert!(!public_ip(a.parse().unwrap()), "{}", a);
    }
}

#[test]
fn urls_in_log_lines_lose_codes_and_bot_tokens() {
    let l = "GET https://sub.example.com/sub/kanki-7-123456789012345678901234567890123456789/json 200; \
                 GET /sub/h/4821930012345678901 200; GET /sub/5550000000000/raw; \
                 POST https://api.telegram.org/bot123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw/sendMessage failed";
    let r = redact(l, &[]);
    for leak in [
        "123456789012345678901234567890123456789",
        "4821930012345678901",
        "5550000000000",
        "AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw",
    ] {
        assert!(!r.contains(leak), "{} in {}", leak, r);
    }
    assert!(
        r.contains("/sub/kanki-7-[secret]/json")
            && r.contains("/sub/h/[secret]")
            && r.contains("/bot123456789:[secret]/sendMessage"),
        "{}",
        r
    );
    // a path without secrets stays readable
    assert_eq!(
        redact("GET /api/users/12 200", &[]),
        "GET /api/users/12 200"
    );
}

#[test]
fn the_client_is_the_last_hop_and_networks_never_widen() {
    let mut h = HeaderMap::new();
    h.append("x-forwarded-for", "6.6.6.6".parse().unwrap());
    h.append("x-forwarded-for", "1.2.3.4, 5.6.7.8".parse().unwrap());
    assert_eq!(
        client_ip(&h),
        "5.6.7.8",
        "the line the proxy added last counts"
    );
    let mut h = HeaderMap::new();
    h.insert("x-forwarded-for", "::ffff:9.9.9.9".parse().unwrap());
    assert_eq!(client_ip(&h), "9.9.9.9");
    assert_eq!(client_ip(&HeaderMap::new()), "0.0.0.0");
    // a broken or too long prefix matches nothing (it used to become /32 or the whole family)
    for bad in [
        "10.0.0.0/x",
        "10.0.0.0/33",
        "::/129",
        "10.0.0.0/",
        "1.2.3.4/-1",
    ] {
        assert!(!in_cidr("10.0.0.5", bad) && !in_cidr("::1", bad), "{}", bad);
    }
    assert!(in_cidr("10.1.2.3", "10.0.0.0/8") && !in_cidr("11.0.0.1", "10.0.0.0/8"));
    // a mapped address is the IPv4 address it carries, both as the client and as the network
    assert!(in_cidr("::ffff:10.1.2.3", "10.0.0.0/8"));
    assert!(
        in_cidr("10.1.2.3", "::ffff:10.0.0.0/104") && !in_cidr("11.1.2.3", "::ffff:10.0.0.0/104")
    );
    assert!(!in_cidr("10.1.2.3", "::ffff:10.0.0.0/64"));
    assert!(in_cidr("2001:db8::1", "2001:db8::/32") && !in_cidr("2001:db9::1", "2001:db8::/32"));
    // the group lookup is thread safe and knows root
    let hs: Vec<_> = (0..8)
        .map(|_| std::thread::spawn(|| gid_of("root")))
        .collect();
    for h in hs {
        assert_eq!(h.join().unwrap(), Some(0));
    }
    assert_eq!(gid_of("no-such-group-kanki"), None);
}

#[tokio::test]
async fn local_targets_are_refused_by_name_and_url() {
    assert!(public_host("localhost", 80, true).await.is_err());
    assert!(public_host("127.0.0.1", 8080, true).await.is_err());
    assert!(public_host("169.254.169.254", 80, true).await.is_err());
    assert!(public_host("10.0.0.5", 2096, false).await.is_err());
    assert!(public_host("10.0.0.5", 2096, true).await.is_ok());
    assert!(public_url("https://127.0.0.1:29332/api/users", false)
        .await
        .is_err());
    assert!(public_url("https://u:p@1.1.1.1/", false).await.is_err());
    assert!(public_url("file:///etc/passwd", false).await.is_err());
    assert!(public_url("https://1.1.1.1/", false).await.is_ok());
}

#[test]
fn private_files_are_0600_and_replace_atomically() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("kanki-priv-{}", rand_token(8)));
    let d = dir.to_str().unwrap().to_string();
    private_dir(&d).unwrap();
    assert_eq!(
        std::fs::metadata(&d).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let f = format!("{}/users.json", d);
    write_private(&f, "one").unwrap();
    write_private(&f, "two").unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "two");
    assert_eq!(
        std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // no temp file is left behind
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
    chmod_if_present(&f, 0o600).unwrap();
    assert_eq!(
        std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
        0o600
    );
    chmod_if_present(&format!("{}/missing", d), 0o600).unwrap();
    std::fs::remove_dir_all(&d).unwrap();
}
