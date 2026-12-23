use serde_json::json;

#[test]
fn the_admin_hears_about_an_ending_certificate_twice_a_day_at_most() {
    let now = 1_800_000_000;
    let st = |days: i64| json!({ "domain": "s.example.com", "cert_end": now + days * 86400 + 60, "renew_error": "port 80 closed" });
    assert!(super::cert_warning(&st(30), now, "").is_none());
    let t = super::cert_warning(&st(3), now, "").unwrap();
    assert!(t.contains("3 روز") && t.contains("port 80 closed"));
    assert!(super::cert_warning(&st(-1), now, "")
        .unwrap()
        .contains("منقضی"));
    // told an hour ago: not again yet
    assert!(super::cert_warning(&st(-1), now, &(now - 3600).to_string()).is_none());
    assert!(super::cert_warning(&json!({ "cert_end": 0 }), now, "").is_none());
}
