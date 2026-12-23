use std::os::unix::fs::PermissionsExt;

fn script(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{}\n", body)).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[test]
fn only_a_program_that_starts_replaces_the_old_one() {
    let dir = std::env::temp_dir().join(format!("kanki-upd-{}", super::rand_token(8)));
    std::fs::create_dir_all(&dir).unwrap();
    let t = std::time::Duration::from_secs(5);
    assert!(super::check_program_as(
        &script(&dir, "good", "echo kanki-panel 9.9.9"),
        t,
        "kanki-panel"
    )
    .is_ok());
    assert!(super::check_program_as(
        &script(&dir, "bad", "echo Exec format error; exit 1"),
        t,
        "kanki-panel"
    )
    .is_err());
    assert!(super::check_program_as(
        &script(&dir, "slow", "sleep 5; echo kanki-panel 1"),
        std::time::Duration::from_millis(300),
        "kanki-panel"
    )
    .is_err());
    // another program's answer is not this one's
    assert!(super::check_program_as(
        &script(&dir, "kt", "echo kanki-tunnel 4.0.1"),
        t,
        "kanki-panel"
    )
    .is_err());
    assert!(super::check_program_as(
        &script(&dir, "kt2", "echo kanki-tunnel 4.0.1"),
        t,
        "kanki-tunnel"
    )
    .is_ok());
    assert!(super::check_program_as(
        &script(&dir, "kt3", "echo kanki-tunnelx 4.0.1"),
        t,
        "kanki-tunnel"
    )
    .is_err());
    // a download that is not a program at all: the old file stays as it was
    let prog = script(&dir, "kanki-panel", "echo kanki-panel 1.0.0");
    assert!(super::swap_program(&prog, b"not a program").is_err());
    assert_eq!(
        std::fs::read_to_string(&prog).unwrap(),
        "#!/bin/sh\necho kanki-panel 1.0.0\n"
    );
    // a good one takes its place, and no temporary file is left
    assert!(super::swap_program(&prog, b"#!/bin/sh\necho kanki-panel 2.0.0\n").is_ok());
    assert!(std::fs::read_to_string(&prog).unwrap().contains("2.0.0"));
    assert!(!std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().ends_with(".new")));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Only what earlier versions left goes: an empty folder, Kanki's own compiled script; anything else there stays
#[test]
fn leftovers_go_and_nothing_else() {
    let dir = std::env::temp_dir().join(format!("kanki-left-{}", super::rand_token(8)));
    let (etc, bin) = (dir.join("etc"), dir.join("bin"));
    for d in ["hy2tun", "kup", "tls"] {
        std::fs::create_dir_all(etc.join(d)).unwrap();
    }
    let cache = bin.join("__pycache__");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(etc.join("kup/keep"), "x").unwrap();
    std::fs::write(cache.join("kanki-watch.cpython-312.pyc"), "x").unwrap();
    std::fs::write(cache.join("other.cpython-312.pyc"), "x").unwrap();
    super::clean_leftovers(&etc, &bin);
    assert!(
        !etc.join("hy2tun").exists() && etc.join("kup/keep").exists() && etc.join("tls").exists()
    );
    assert!(
        !cache.join("kanki-watch.cpython-312.pyc").exists()
            && cache.join("other.cpython-312.pyc").exists()
    );
    std::fs::remove_file(cache.join("other.cpython-312.pyc")).unwrap();
    super::clean_leftovers(&etc, &bin);
    assert!(!cache.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}
