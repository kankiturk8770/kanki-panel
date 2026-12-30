/// A drained server keeps the users it had, on every core, and takes no new one: not even one who
/// opened the subscription (that made a key there, and a key was what «already there» meant)
#[test]
fn a_drained_server_takes_no_new_user() {
    let app = crate::test_app();
    app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,online,endpoint_mode,accept_all) VALUES('n1','DE','https://a','','t',1,'panel',1)", &[]).unwrap();
    let old = app
        .db
        .create_user("old", 0.0, 30, 1, "hy2", "", "", 0)
        .unwrap();
    app.db
        .exec("UPDATE nodes SET drain=1 WHERE id='n1'", &[])
        .unwrap();
    let n = app.db.node("n1").unwrap();
    app.db.drain_changed(&n);
    let new = app
        .db
        .create_user("new", 0.0, 30, 1, "hy2", "", "", 0)
        .unwrap();
    let named = app
        .db
        .create_user("named", 0.0, 30, 1, "hy2", "n1", "", 0)
        .unwrap();
    // the new one opens its subscription: the drained server is not in it
    assert!(crate::api::user_nodes(&app, &new)
        .iter()
        .all(|x| x.id != "n1"));
    assert!(crate::api::user_nodes(&app, &old)
        .iter()
        .any(|x| x.id == "n1"));
    let (req, ..) = super::desired_for(
        &app,
        &Default::default(),
        &app.db.users(),
        &n,
        &Default::default(),
    );
    let names: Vec<&String> = req.hy2.values().collect();
    assert!(
        names.contains(&&old.username)
            && names.contains(&&named.username)
            && !names.contains(&&new.username)
    );
    // its number goes to another user one day: no place on the drained server comes with it
    app.db.delete_user(old.id).unwrap();
    app.db.set("freed_numbers", "");
    let again = app
        .db
        .create_user("again", 0.0, 30, 1, "hy2", "", "", 0)
        .unwrap();
    assert_eq!(again.id, old.id);
    assert!(crate::api::user_nodes(&app, &again)
        .iter()
        .all(|x| x.id != "n1"));
    // drain off: everyone again
    app.db
        .exec("UPDATE nodes SET drain=0 WHERE id='n1'", &[])
        .unwrap();
    let n = app.db.node("n1").unwrap();
    app.db.drain_changed(&n);
    let (req, ..) = super::desired_for(
        &app,
        &Default::default(),
        &app.db.users(),
        &n,
        &Default::default(),
    );
    assert!(req.hy2.values().any(|x| x == &new.username));
}
