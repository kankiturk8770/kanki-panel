//! Tests of `hy2`
use super::*;

#[test]
fn the_acl_is_added_or_widened_never_doubled() {
    let base = "listen: :8443\nauth:\n  type: http\n";
    let a = with_acl(base).unwrap();
    assert!(a.contains("reject(169.254.0.0/16)") && a.contains("reject(10.0.0.0/8)"));
    assert_eq!(with_acl(&a), None);
    for o in OLD_ACLS {
        let old = format!("{}{}", base, o);
        let w = with_acl(&old).unwrap();
        assert_eq!(w.matches("acl:").count(), 1);
        assert_eq!(w, format!("{}{}", base, ACL));
        assert_eq!(with_acl(&w), None);
    }
    for net in ["::/128", "ff00::/8", "192.168.0.0/16"] {
        assert!(ACL.contains(&format!("reject({})", net)), "{}", net);
    }
    // Go reads ::ffff:0:0/96 as every IPv4 address: it must never be refused
    assert!(!ACL.contains("::ffff:0:0"));
    // the admin's own ACL stays
    assert_eq!(with_acl("acl:\n  inline:\n    - direct(all)\n"), None);
}

#[test]
fn the_auth_url_gets_a_key_once() {
    let conf = "listen: :8443\nauth:\n  type: http\n  http:\n    url: http://127.0.0.1:2096/hy2/auth\ntrafficStats:\n  listen: 127.0.0.1:9999\n";
    let key = "a".repeat(48);
    let (new, k) = with_auth_key(conf, &key).unwrap();
    assert_eq!(k, key);
    assert!(new.contains(&format!(
        "    url: http://127.0.0.1:2096/hy2/auth?k={}\n",
        key
    )));
    assert_eq!(new.replace(&format!("?k={}", key), ""), conf);
    // a second time: the key already there is kept, nothing changes
    let (again, k2) = with_auth_key(&new, &"b".repeat(48)).unwrap();
    assert_eq!((again.as_str(), k2.as_str()), (new.as_str(), key.as_str()));
    // no such URL (no Hysteria, or an auth somebody else wrote): left alone
    assert!(with_auth_key("auth:\n  type: password\n  password: x\n", &key).is_none());
    assert!(with_auth_key("auth:\n  http:\n    url: https://example.net/auth\n", &key).is_none());
    // a key too short to be ours is not trusted
    assert!(with_auth_key("    url: http://127.0.0.1:1/hy2/auth?k=short\n", &key).is_none());
}

#[test]
fn a_quoted_commented_or_queried_auth_url_gets_its_key_right() {
    let key = "c".repeat(48);
    // quoted, with a comment after it
    let q = "auth:\n  http:\n    url: \"http://127.0.0.1:2096/hy2/auth\" # kanki\n";
    let (new, k) = with_auth_key(q, &key).unwrap();
    assert_eq!(k, key);
    assert_eq!(
        new,
        format!(
            "auth:\n  http:\n    url: \"http://127.0.0.1:2096/hy2/auth?k={}\" # kanki\n",
            key
        )
    );
    let s1 = "    url: 'http://127.0.0.1:2096/hy2/auth'\n";
    assert_eq!(
        with_auth_key(s1, &key).unwrap().0,
        format!("    url: 'http://127.0.0.1:2096/hy2/auth?k={}'\n", key)
    );
    // bare with a comment: the key goes in the URL, never after the comment
    let c = "    url: http://127.0.0.1:2096/hy2/auth   # login check\n";
    assert_eq!(
        with_auth_key(c, &key).unwrap().0,
        format!(
            "    url: http://127.0.0.1:2096/hy2/auth?k={}   # login check\n",
            key
        )
    );
    // a query of its own: `&k=`; a key already in a query is found and kept
    let qq = "    url: http://127.0.0.1:2096/hy2/auth?node=a\n";
    let (n2, _) = with_auth_key(qq, &key).unwrap();
    assert_eq!(
        n2,
        format!("    url: http://127.0.0.1:2096/hy2/auth?node=a&k={}\n", key)
    );
    let (n3, k3) = with_auth_key(&n2, &"d".repeat(48)).unwrap();
    assert_eq!((n3.as_str(), k3.as_str()), (n2.as_str(), key.as_str()));
    // `/hy2/auth` only in the query, or a commented-out line, is not ours
    assert!(with_auth_key("    url: http://127.0.0.1:2096/x?next=/hy2/auth\n", &key).is_none());
    assert!(with_auth_key("    # url: http://127.0.0.1:2096/hy2/auth\n", &key).is_none());
    // a broken quote is left alone
    assert!(with_auth_key("    url: \"http://127.0.0.1:2096/hy2/auth\n", &key).is_none());
}

fn key_dir() -> (std::path::PathBuf, String, String, String) {
    let d = std::env::temp_dir().join(format!("kanki-hy2key-{}", crate::util::rand_token(8)));
    std::fs::create_dir_all(&d).unwrap();
    let f = |n: &str| d.join(n).to_str().unwrap().to_string();
    let (c, k, m) = (f("config.yaml"), f("hy2-auth.key"), f("keyless"));
    (d, c, k, m)
}

const CONF0: &str = "auth:\n  type: http\n  http:\n    url: http://127.0.0.1:2096/hy2/auth\n";

#[test]
fn the_key_file_is_written_before_the_restart_and_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let (d, conf, key, mark) = key_dir();
    std::fs::write(&conf, CONF0).unwrap();
    std::fs::write(&mark, "old").unwrap();
    let fresh = "e".repeat(48);
    let p = KeyPaths {
        conf: &conf,
        key: &key,
        mark: &mark,
    };
    // when Hysteria restarts, the key it will send is already in the file `/hy2/auth` reads
    let seen = std::cell::RefCell::new(None);
    let restart = || {
        *seen.borrow_mut() = key_in(&key);
        Ok(true)
    };
    apply_auth_key(&p, &fresh, &|| true, &restart).unwrap();
    assert_eq!(seen.borrow().as_deref(), Some(fresh.as_str()));
    assert_eq!(
        std::fs::metadata(&key).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(std::fs::read_to_string(&conf)
        .unwrap()
        .contains(&format!("?k={}", fresh)));
    assert!(!std::path::Path::new(&mark).exists());
    // the second run changes nothing and restarts nothing
    apply_auth_key(&p, &"f".repeat(48), &|| true, &|| panic!("no restart")).unwrap();
    assert_eq!(key_in(&key), Some(fresh));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_hysteria_that_does_not_start_with_the_key_gets_its_old_config_and_no_key_is_asked() {
    let (d, conf, key, mark) = key_dir();
    std::fs::write(&conf, CONF0).unwrap();
    let p = KeyPaths {
        conf: &conf,
        key: &key,
        mark: &mark,
    };
    // it runs with the old config only
    let restart = || Ok(std::fs::read_to_string(&conf).unwrap() == CONF0);
    apply_auth_key(&p, &"g".repeat(48), &|| true, &restart).unwrap();
    assert_eq!(std::fs::read_to_string(&conf).unwrap(), CONF0);
    assert_eq!(key_in(&key), None);
    assert!(std::path::Path::new(&mark).exists());
    // a restart that fails is an error (tried again), with the old config back as well
    std::fs::remove_file(&mark).unwrap();
    let r = apply_auth_key(&p, &"h".repeat(48), &|| true, &|| {
        Err("systemctl: no".into())
    });
    assert!(r.is_err());
    assert_eq!(std::fs::read_to_string(&conf).unwrap(), CONF0);
    assert_eq!(key_in(&key), None);
    assert!(std::path::Path::new(&mark).exists());
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_key_file_that_cannot_be_written_leaves_hysteria_untouched() {
    let (d, conf, _, mark) = key_dir();
    std::fs::write(&conf, CONF0).unwrap();
    let bad = d.join("missing-dir").join("hy2-auth.key");
    let p = KeyPaths {
        conf: &conf,
        key: bad.to_str().unwrap(),
        mark: &mark,
    };
    let key = "i".repeat(48);
    let r = apply_auth_key(&p, &key, &|| true, &|| panic!("no restart"));
    assert!(r.unwrap_err().contains("auth key"));
    assert_eq!(std::fs::read_to_string(&conf).unwrap(), CONF0);
    // no Hysteria here: nothing to do
    std::fs::remove_file(&conf).unwrap();
    assert!(apply_auth_key(&p, &key, &|| true, &|| panic!("no restart")).is_ok());
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_config_hysteria_does_not_take_never_stays() {
    let (d, path, _, _) = key_dir();
    std::fs::write(&path, "old").unwrap();
    let now = || std::fs::read_to_string(&path).unwrap();
    let runs_with = |good: &'static str| {
        let path = path.clone();
        move || -> Result<bool, String> {
            Ok(std::fs::read_to_string(&path).unwrap().contains(good))
        }
    };
    assert!(starts_with(&path, "old", "new 1", &|| true, &runs_with("new")).unwrap());
    assert_eq!(now(), "new 1");
    assert!(!starts_with(&path, "old", "new 2", &|| true, &runs_with("old")).unwrap());
    assert_eq!(now(), "old");
    // it was not running: nothing is started, the config waits for its next start
    assert!(starts_with(&path, "old", "new 3", &|| false, &|| panic!("no restart")).unwrap());
    assert_eq!(now(), "new 3");
    // it starts with neither
    let e = starts_with(&path, "old", "new 4", &|| true, &|| Ok(false)).unwrap_err();
    assert!(e.contains("previous config either"), "{}", e);
    assert_eq!(now(), "old");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_certificate_is_known_by_its_fingerprint() {
    let pem = "-----BEGIN CERTIFICATE-----\naGVs\nbG8=\n-----END CERTIFICATE-----\n-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
    assert_eq!(
        cert_pin(pem).as_deref(),
        Some("2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824")
    );
    assert_eq!(cert_pin("nothing"), None);
}

#[test]
fn its_own_api_is_found_in_the_config() {
    let c =
        "listen: :8443\ntrafficStats:\n  listen: 127.0.0.1:9999\n  secret: x\nacl:\n  inline: []\n";
    assert_eq!(api_addr(c), Some(([127, 0, 0, 1], 9999).into()));
    assert_eq!(api_addr("listen: :8443\n"), None);
    assert_eq!(
        api_addr("trafficStats:\n  secret: x\nother:\n  listen: 1.1.1.1:1\n"),
        None
    );
}
