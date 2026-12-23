#[test]
fn a_panel_without_nodepins_still_backs_up() {
    let app = crate::test_app();
    let dir = std::path::PathBuf::from(app.data_dir());
    assert!(!dir.join("nodepins").exists());
    // 3.69: never without a passphrase
    assert!(super::make_archive(&app, "").is_err());
    let (bytes, name) =
        super::make_archive(&app, "a-long-enough-pass").expect("backup without nodepins");
    assert!(name.ends_with(".kbk") && crate::bkcrypt::is_sealed(&bytes));
    // with a pin it is taken along
    std::fs::create_dir_all(dir.join("nodepins")).unwrap();
    std::fs::write(dir.join("nodepins/a.pin"), "x").unwrap();
    assert!(super::make_archive(&app, "a-long-enough-pass").is_ok());
    // nothing is left in the work folder (the plain archive and the snapshot are gone)
    let left: Vec<_> = std::fs::read_dir(dir.join("tmp"))
        .map(|r| r.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(left.is_empty(), "{:?}", left);
    let _ = std::fs::remove_dir_all(&dir);
}
