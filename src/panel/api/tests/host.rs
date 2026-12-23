/// 3.85: an IPv6 address is one host, not a host and a port
#[test]
fn hosts_of_addresses_keep_ipv6_whole() {
    use super::host_part;
    assert_eq!(host_part("https://[2001:db8::1]:8443/agent"), "2001:db8::1");
    assert_eq!(host_part("[2001:db8::1]:51820"), "2001:db8::1");
    assert_eq!(host_part("2001:db8::1"), "2001:db8::1");
    assert_eq!(
        host_part(" http://vpn.example.com:2096/x?y "),
        "vpn.example.com"
    );
    assert_eq!(host_part("1.2.3.4:443"), "1.2.3.4");
    assert_eq!(host_part("1.2.3.4"), "1.2.3.4");
    assert_eq!(host_part(""), "");
}
