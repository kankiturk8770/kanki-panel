/// 3.85.2: a node gets every Hysteria2 user's derived password and only a digest of the account code; a login with
/// the code of a link from before 3.51 still names its user, the digest itself or a wrong code names nobody
#[test]
fn a_node_never_gets_the_account_code() {
    let app = crate::test_app();
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online,endpoint_mode,accept_all) VALUES('n1','DE','https://a','','t',1,'panel',1)", &[]).unwrap();
    let u = app
        .db
        .create_user("ali", 0.0, 30, 1, "hy2", "", "", 0)
        .unwrap();
    let n = app.db.node("n1").unwrap();
    let (req, _) = super::desired_for(
        &app,
        &Default::default(),
        &app.db.users(),
        &n,
        &Default::default(),
    );
    let wire = serde_json::to_string(&req).unwrap();
    assert!(!wire.contains(&u.code), "the account code went to the node");
    let pass = crate::creds::hy2_pass(&u);
    assert_eq!(
        crate::hy2::allowed_name(&req.hy2, &pass).as_deref(),
        Some("ali")
    );
    assert_eq!(
        crate::hy2::allowed_name(&req.hy2, &u.code).as_deref(),
        Some("ali")
    );
    let digest = crate::hy2::code_key(&u.code);
    assert!(req.hy2.contains_key(&digest));
    for wrong in [
        digest.as_str(),
        "",
        "123456789012345678901234567890123456789",
    ] {
        assert_eq!(crate::hy2::allowed_name(&req.hy2, wrong), None, "{}", wrong);
    }
}
