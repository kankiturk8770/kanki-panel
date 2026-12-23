#[test]
fn every_script_gets_the_version() {
    let h = super::versioned("<script src=\"/assets/kanki-hub.js\"></script><script src=\"/assets/a.js?x=1\"></script><img src=\"/other.png\">", "3.12.0");
    assert_eq!(h, "<script src=\"/assets/kanki-hub.js?v=3.12.0\"></script><script src=\"/assets/a.js?x=1\"></script><img src=\"/other.png\">");
    let page = super::admin_page();
    assert!(page.contains("/assets/kanki-panel.js?v="));
    assert!(!page.contains("/assets/kanki-panel.js\""));
    assert!(page.contains("/assets/kanki-panel.css?v="));
    let c = super::versioned(
        "<link rel=\"stylesheet\" href=\"/assets/x.css\"><a href=\"/y\">",
        "1.0.0",
    );
    assert_eq!(
        c,
        "<link rel=\"stylesheet\" href=\"/assets/x.css?v=1.0.0\"><a href=\"/y\">"
    );
}
