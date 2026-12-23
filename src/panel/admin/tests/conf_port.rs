#[test]
fn a_comment_after_the_port_is_not_part_of_it() {
    assert_eq!(
        super::port_of_line("[Interface]\nListenPort = 51820 # moved\n", "ListenPort"),
        Some(51820)
    );
    assert_eq!(
        super::port_of_line("HY2_PORT=\"8443\"\n", "HY2_PORT"),
        Some(8443)
    );
    assert_eq!(
        super::port_of_line("ListenPort = 70000\n", "ListenPort"),
        None
    );
    assert_eq!(
        super::port_of_line("# ListenPort = 1\n", "ListenPort"),
        None
    );
}
/// 3.85: a token with multi-byte characters is cut by character, never inside one
#[test]
fn a_masked_secret_keeps_whole_characters() {
    assert_eq!(super::mask("123456:ABCDEFGHijkl"), "123456…ijkl");
    assert_eq!(super::mask("توکنِ‌خیلی‌بلندِ‌ربات"), "توکنِ‌…ربات");
    assert_eq!(super::mask("short"), "");
    assert_eq!(super::mask("ééééééééééé"), "éééééé…éééé");
}
