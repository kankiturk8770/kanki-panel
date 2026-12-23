use crate::db::toggle_proto;

#[test]
fn adds_and_removes_one_protocol() {
    assert_eq!(
        toggle_proto("wg,awg", "xray", true).as_deref(),
        Some("wg,awg,xray")
    );
    assert_eq!(
        toggle_proto("wg,xray,awg", "xray", false).as_deref(),
        Some("wg,awg")
    );
    assert_eq!(toggle_proto("", "xray", true).as_deref(), Some("xray"));
    assert_eq!(toggle_proto("xray", "xray", false).as_deref(), Some(""));
}

#[test]
fn leaves_users_that_already_match() {
    assert_eq!(toggle_proto("wg,xray", "xray", true), None);
    assert_eq!(toggle_proto("wg", "xray", false), None);
    // a name that only contains the protocol is a different protocol
    assert_eq!(toggle_proto("xray2", "xray", false), None);
}
