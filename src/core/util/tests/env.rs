#[test]
fn a_bad_byte_in_one_line_keeps_the_others() {
    let p = std::env::temp_dir().join(format!("kanki-env-{}", super::rand_token(8)));
    std::fs::write(
        &p,
        b"PANEL_PORT=20973\nLOCAL_NAME=Ger\xe9many\nDOMAIN=a.b\n",
    )
    .unwrap();
    let m = super::load_env(p.to_str().unwrap());
    let _ = std::fs::remove_file(&p);
    assert_eq!(m.get("PANEL_PORT").map(|s| s.as_str()), Some("20973"));
    assert_eq!(m.get("DOMAIN").map(|s| s.as_str()), Some("a.b"));
}
