#[test]
fn the_panel_script_is_its_parts_in_order() {
    let js = super::PANEL_JS;
    assert!(js.starts_with("// Kanki Panel: the whole panel script."));
    // every page and the start code are in, in the order they depend on each other
    let at = |s: &str| js.find(s).unwrap_or_else(|| panic!("missing {}", s));
    assert!(
        at("function kuHead") < at("var FA={")
            && at("var FA={") < at("function t(k)")
            && at("function t(k)") < at("function pBots()")
    );
    assert!(
        at("function pBots()")
            < at("// ==================================================================== start")
    );
    // a part that does not end with a new line would glue its last line to the next part's first one
    for p in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/panel/js")).unwrap() {
        let p = p.unwrap().path();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(
            text.ends_with('\n') || p.file_name().unwrap().to_string_lossy().starts_with("18-"),
            "{:?}",
            p
        );
    }
}

/// Every file of the look is served, in the order of its number (a file left out of the list would go unseen)
#[test]
fn the_panel_look_is_its_parts_in_order() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/panel/css");
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|f| f.unwrap().path())
        .collect();
    files.sort();
    let all: String = files
        .iter()
        .map(|f| std::fs::read_to_string(f).unwrap())
        .collect();
    assert!(all == super::PANEL_CSS, "{files:?}");
}
