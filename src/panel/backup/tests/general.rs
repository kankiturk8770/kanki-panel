fn tmpdir(tag: &str) -> String {
    let d = std::env::temp_dir().join(format!(
        "kanki-bk-test-{}-{}",
        tag,
        crate::util::rand_token(8)
    ));
    std::fs::create_dir_all(&d).unwrap();
    d.to_string_lossy().to_string()
}

/// certbot's folders of a domain as certbot makes them, under `root/letsencrypt`
fn le_tree(root: &str, d: &str, link: &str) {
    let le = format!("{}/letsencrypt", root);
    std::fs::create_dir_all(format!("{}/archive/{}", le, d)).unwrap();
    std::fs::create_dir_all(format!("{}/live/{}", le, d)).unwrap();
    std::fs::create_dir_all(format!("{}/renewal", le)).unwrap();
    std::fs::create_dir_all(format!("{}/accounts/acme/x", le)).unwrap();
    for n in ["cert", "chain", "fullchain", "privkey"] {
        std::fs::write(
            format!("{}/archive/{}/{}1.pem", le, d, n),
            format!("{} {}", d, n),
        )
        .unwrap();
        let target = if n == "privkey" {
            link.to_string()
        } else {
            format!("../../archive/{}/{}1.pem", d, n)
        };
        std::os::unix::fs::symlink(target, format!("{}/live/{}/{}.pem", le, d, n)).unwrap();
    }
    std::fs::write(format!("{}/renewal/{}.conf", le, d), "version = 2").unwrap();
    std::fs::write(format!("{}/accounts/acme/x/private_key.json", le), "{}").unwrap();
}

#[test]
fn certificates_come_back_and_bad_links_do_not() {
    let src = tmpdir("le-src");
    le_tree(
        &src,
        "xr.example.com",
        "../../archive/xr.example.com/privkey1.pem",
    );
    // a link that leaves its own archive: that domain is left out
    le_tree(&src, "evil.example.com", "/etc/shadow");
    le_tree(
        &src,
        "bad.example.com",
        "../../archive/xr.example.com/privkey1.pem",
    );
    let tgz = format!("{}/le.tgz", src);
    super::run("tar", &["-czf", &tgz, "-C", &src, "letsencrypt"], None).unwrap();
    let dst = tmpdir("le-dst");
    // a certificate this machine already has stays as it is
    std::fs::create_dir_all(format!("{}/live/keep.example.com", dst)).unwrap();
    le_tree(
        &src,
        "keep.example.com",
        "../../archive/keep.example.com/privkey1.pem",
    );
    super::run("tar", &["-czf", &tgz, "-C", &src, "letsencrypt"], None).unwrap();
    assert_eq!(super::le_restore(&tgz, &dst).unwrap(), 1);
    let key = std::fs::read_to_string(format!("{}/live/xr.example.com/privkey.pem", dst)).unwrap();
    assert_eq!(key, "xr.example.com privkey");
    assert_eq!(
        std::fs::read_link(format!("{}/live/xr.example.com/fullchain.pem", dst))
            .unwrap()
            .to_string_lossy(),
        "../../archive/xr.example.com/fullchain1.pem"
    );
    assert!(std::path::Path::new(&format!("{}/renewal/xr.example.com.conf", dst)).exists());
    assert!(std::path::Path::new(&format!("{}/accounts/acme/x/private_key.json", dst)).exists());
    for d in ["evil.example.com", "bad.example.com"] {
        assert!(
            !std::path::Path::new(&format!("{}/live/{}", dst, d)).exists(),
            "{}",
            d
        );
    }
    assert!(std::fs::read_dir(format!("{}/live/keep.example.com", dst))
        .unwrap()
        .next()
        .is_none());
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&dst);
}

#[test]
fn a_chat_database_in_an_old_backup_is_left_out() {
    let x = tmpdir("chat-x");
    std::fs::create_dir_all(format!("{}/emergency", x)).unwrap();
    let c = rusqlite::Connection::open(format!("{}/emergency/chat.db", x)).unwrap();
    c.execute_batch("CREATE TABLE m(t TEXT); INSERT INTO m VALUES('from the backup');")
        .unwrap();
    drop(c);
    let here = tmpdir("chat-here");
    let le = format!("{}/le", here);
    assert!(super::restore_extra_to(&x, &le).is_empty());
    assert!(!std::path::Path::new(&format!("{}/emergency", here)).exists());
    let _ = std::fs::remove_dir_all(&x);
    let _ = std::fs::remove_dir_all(&here);
}

#[test]
fn a_restored_database_waits_for_the_next_start() {
    let d = tmpdir("pending");
    let c = rusqlite::Connection::open(format!("{}/kanki.db", d)).unwrap();
    c.execute_batch("CREATE TABLE t(v TEXT); INSERT INTO t VALUES('old');")
        .unwrap();
    drop(c);
    std::fs::write(format!("{}/kanki.db-wal", d), "a log of the old database").unwrap();
    let n = rusqlite::Connection::open(format!("{}/{}", d, super::PENDING)).unwrap();
    n.execute_batch(
        "PRAGMA journal_mode=DELETE; CREATE TABLE t(v TEXT); INSERT INTO t VALUES('restored');",
    )
    .unwrap();
    drop(n);
    super::take_pending(&d);
    assert!(!std::path::Path::new(&format!("{}/{}", d, super::PENDING)).exists());
    assert!(!std::path::Path::new(&format!("{}/kanki.db-wal", d)).exists());
    let v: String = rusqlite::Connection::open(format!("{}/kanki.db", d))
        .unwrap()
        .query_row("SELECT v FROM t", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, "restored");
    // a broken file waiting there is thrown away, the database stays
    std::fs::write(format!("{}/{}", d, super::PENDING), "junk").unwrap();
    super::take_pending(&d);
    let v: String = rusqlite::Connection::open(format!("{}/kanki.db", d))
        .unwrap()
        .query_row("SELECT v FROM t", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, "restored");
    let _ = std::fs::remove_dir_all(&d);
}
