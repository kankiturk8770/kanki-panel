use super::*;
use crate::release::tests::Signer;

fn prog(text: &str) -> Vec<u8> {
    format!("#!/bin/sh\necho kanki-tunnel {}\n", text).into_bytes()
}

fn signed(s: &Signer, bytes: &[u8], comment: &str) -> Program {
    Program {
        bytes: bytes.to_vec(),
        sha: crate::release::sha256_hex(bytes),
        sig: s.sign(bytes, comment, true),
    }
}

fn setup(s: &Signer) -> (PathBuf, Install) {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("kt-upd-{}", crate::util::rand_token(8)));
    let etc = dir.join("etc");
    std::fs::create_dir_all(&etc).unwrap();
    std::fs::set_permissions(&etc, std::fs::Permissions::from_mode(0o700)).unwrap();
    let i = Install {
        key: s.public(),
        bin: dir.join("kanki-tunnel"),
        prev: dir.join("kanki-tunnel.prev"),
        dirs: vec![etc, dir.join("missing")],
        units: vec![],
    };
    (dir, i)
}

fn put(i: &Install, bytes: &[u8]) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(&i.bin, bytes).unwrap();
    std::fs::set_permissions(&i.bin, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn only_a_checked_new_program_replaces_kanki_tunnel() {
    use std::os::unix::fs::PermissionsExt;
    let s = Signer::new();
    let (dir, i) = setup(&s);
    let new = signed(&s, &prog("4.0.1"), "kanki-tunnel 4.0.1");
    // not installed on this machine: nothing is written
    assert_eq!(install(&i, &new), Ok(Done::Absent));
    assert!(!i.bin.exists());
    let old = prog("4.0.0");
    put(&i, &old);
    // a file that is not the announced one, or not a kanki-tunnel program: the old one stays
    let mut other = signed(&s, &prog("4.0.1"), "kanki-tunnel 4.0.1");
    other.bytes = b"tampered".to_vec();
    assert!(install(&i, &other).is_err());
    let wrong = signed(
        &s,
        b"#!/bin/sh\necho kanki-panel 9.9.9\n",
        "kanki-tunnel 9.9.9",
    );
    assert!(install(&i, &wrong).is_err());
    assert_eq!(std::fs::read(&i.bin).unwrap(), old);
    // the new program: in place, the old one kept, the shared folder enterable again
    assert_eq!(install(&i, &new), Ok(Done::Updated));
    assert_eq!(std::fs::read(&i.bin).unwrap(), new.bytes);
    assert_eq!(std::fs::read(&i.prev).unwrap(), old);
    let mode = std::fs::metadata(&i.dirs[0]).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755);
    // asked again (the next agent round): nothing to do
    assert_eq!(install(&i, &new), Ok(Done::Current));
    assert_eq!(std::fs::read(&i.prev).unwrap(), old);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 4.6.1: whoever changes the release page of kanki-tunnel (or the panel) has a file and its sha256, not a signature
#[test]
fn a_program_nobody_signed_or_an_old_release_is_not_installed() {
    let s = Signer::new();
    let (dir, i) = setup(&s);
    let old = prog("4.3.2");
    put(&i, &old);
    let evil = prog("9.9.9; id");
    let refused = |p: &Program, why: &str| {
        let e = install(&i, p).unwrap_err();
        assert!(e.contains(why), "{}", e);
        assert_eq!(std::fs::read(&i.bin).unwrap(), old);
        assert!(!i.prev.exists());
    };
    // no signature, one of another key, the real one of another file, one of the panel's program
    let mut p = signed(&s, &evil, "kanki-tunnel 9.9.9");
    p.sig = String::new();
    refused(&p, "not a minisign signature");
    refused(
        &signed(&Signer::new(), &evil, "kanki-tunnel 9.9.9"),
        "another key",
    );
    let mut p = signed(&s, &evil, "kanki-tunnel 9.9.9");
    p.sig = s.sign(&prog("4.3.3"), "kanki-tunnel 4.3.3", true);
    refused(&p, "bad signature");
    refused(
        &signed(&s, &evil, "kanki-panel 9.9.9"),
        "not the signature of a kanki-tunnel release",
    );
    // a real release from before
    refused(
        &signed(&s, &prog("4.3.1"), "kanki-tunnel 4.3.1"),
        "older than the program here",
    );
    // the same version built again is taken, and a program that no longer starts is replaced
    let again = [prog("4.3.2"), b"# built again\n".to_vec()].concat();
    let again = signed(&s, &again, "kanki-tunnel 4.3.2");
    assert_eq!(install(&i, &again), Ok(Done::Updated));
    put(&i, b"broken");
    let next = signed(&s, &prog("4.3.3"), "kanki-tunnel 4.3.3");
    assert_eq!(install(&i, &next), Ok(Done::Updated));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A release page with these files, and how often the program itself was taken
async fn page(files: Vec<(&'static str, Vec<u8>)>) -> (String, tokio::task::JoinHandle<()>) {
    let mut r = axum::Router::new();
    for (ext, body) in files {
        r = r.route(
            &format!("/{}{}", ASSET, ext),
            axum::routing::get(move || async move { body }),
        );
    }
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/{}", l.local_addr().unwrap(), ASSET);
    let h = tokio::spawn(async move { axum::serve(l, r).await.unwrap() });
    (base, h)
}

#[tokio::test]
async fn the_panel_takes_only_a_signed_release_and_hands_the_signature_on() {
    let app = crate::test_app();
    let s = Signer::new();
    let key = s.public();
    let p = signed(&s, &prog("4.3.2"), "kanki-tunnel 4.3.2");
    let sum = format!("{}  {}\n", p.sha, ASSET).into_bytes();
    let sig = p.sig.clone().into_bytes();
    open_window(&app);
    // a release without a signature, and one that somebody else signed: nothing is taken, nothing is announced
    let (base, h) = page(vec![("", p.bytes.clone()), (".sha256", sum.clone())]).await;
    let e = fetch_from(&app, &base, &key).await.unwrap_err();
    assert!(e.contains("minisig: GitHub answered 404"), "{}", e);
    h.abort();
    let theirs = Signer::new().sign(&p.bytes, "kanki-tunnel 4.3.2", true);
    let (base, h) = page(vec![
        ("", p.bytes.clone()),
        (".sha256", sum.clone()),
        (".minisig", theirs.into_bytes()),
    ])
    .await;
    let e = fetch_from(&app, &base, &key).await.unwrap_err();
    assert!(e.contains("another key"), "{}", e);
    assert!(wanted(&app).is_none() && !cache(&app).exists());
    h.abort();
    // the panel of before 4.6.1 left the program without its signature: it is not handed out; the signature is
    // fetched alone (this page has no program)
    std::fs::create_dir_all(cache(&app).parent().unwrap()).unwrap();
    std::fs::write(cache(&app), &p.bytes).unwrap();
    app.db.set(SHA_KEY, &p.sha);
    assert!(program(&app).is_err());
    let (base, h) = page(vec![(".sha256", sum), (".minisig", sig)]).await;
    fetch_from(&app, &base, &key).await.unwrap();
    h.abort();
    let got = program(&app).unwrap();
    assert_eq!((got.bytes, got.sha, got.sig), (p.bytes, p.sha, p.sig));
}

#[test]
fn agents_are_told_only_during_an_update() {
    let app = crate::test_app();
    assert!(wanted(&app).is_none());
    app.db.set(SHA_KEY, &"a".repeat(64));
    assert!(wanted(&app).is_none(), "no update asked for");
    open_window(&app);
    assert_eq!(wanted(&app), Some("a".repeat(64)));
    // the cache does not hold that program: nothing is handed out
    assert!(program(&app).is_err());
    let bytes = prog("4.0.1");
    let file = cache(&app);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, &bytes).unwrap();
    std::fs::write(cached_sig(&app), "sig").unwrap();
    app.db.set(SHA_KEY, &crate::release::sha256_hex(&bytes));
    assert_eq!(program(&app).unwrap().bytes, bytes);
    app.db.set(UNTIL_KEY, &(crate::util::now() - 1).to_string());
    assert!(program(&app).is_err(), "the window is over");
    assert_eq!(
        sum_of(&format!("{}  {}", "AB".repeat(32), ASSET)),
        Some("ab".repeat(32))
    );
    assert!(sum_of("abc file").is_none());
}
