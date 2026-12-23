use super::{wg_names, WgRoute};

/// WireGuard / AmneziaWG: ^[a-zA-Z0-9_.-]{1,15}$ after ".conf" is cut off
fn ok(f: &str) -> bool {
    let n = f.strip_suffix(".conf").unwrap();
    (1..=15).contains(&n.len())
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

fn r(iran: bool, cc: &str, _server: &str) -> WgRoute {
    WgRoute {
        iran,
        cc: cc.into(),
        awg: false,
    }
}

/// 4.1: a customer opened the AmneziaWG file of a server in the plain WireGuard app, where it can never connect:
/// its name says which app it is for, and counting one kind never renames the other
#[test]
fn a_file_only_the_amnezia_apps_open_says_so() {
    let a = |iran: bool, cc: &str| WgRoute {
        awg: true,
        ..r(iran, cc, "")
    };
    let names = wg_names(&[
        a(false, "DE"),
        r(true, "DE", ""),
        a(true, "DE"),
        a(true, "DE"),
        a(true, "LU"),
        a(true, ""),
        a(true, ""),
    ]);
    assert_eq!(
        names,
        vec![
            "Amz.DE.conf",
            "Iran.Germany.conf",
            "Amz.Iran.DE.conf",
            "Amz.Iran.DE2.conf",
            "Amz.Iran.LU.conf",
            "Amz.Iran.Srv.conf",
            "Amz.Iran.Srv2.conf"
        ]
    );
    for n in &names {
        assert!(ok(n), "{}", n);
    }
}

#[test]
fn readable_names_show_the_route_and_fit_wireguard() {
    let names = wg_names(&[
        r(false, "SE", "s1"),
        r(true, "DE", "de"),
        r(true, "SE", "s1"),
        r(true, "TR", "t"),
        r(true, "NL", "n"),
        r(false, "NL", "n"),
        r(false, "GB", "g"),
        r(false, "DE", "de"),
    ]);
    assert_eq!(
        names,
        vec![
            "Sweden.conf",
            "Iran.Germany.conf",
            "Iran.Sweden.conf",
            "Iran.Turkey.conf",
            "Iran.NL.conf",
            "NL.conf",
            "UK.conf",
            "Germany.conf"
        ]
    );
    for n in &names {
        assert!(ok(n), "{}", n);
    }
}

#[test]
fn a_second_config_of_a_route_gets_a_number_and_no_name_leaks_an_address() {
    let names = wg_names(&[
        r(true, "DE", "a"),
        r(true, "DE", "b"),
        r(true, "DE", "c"),
        r(false, "DE", "a"),
        r(false, "DE", "b"),
    ]);
    assert_eq!(
        names,
        vec![
            "Iran.Germany.conf",
            "Iran.DE2.conf",
            "Iran.DE3.conf",
            "Germany.conf",
            "DE2.conf"
        ]
    );
    // unknown exits are «Server», never the server's name (it may be its address)
    let names = wg_names(&[
        r(false, "", "203.0.113.7"),
        r(true, "", "Finland-2 🇫🇮"),
        r(true, "", "سرور"),
        r(true, "XX", "x"),
        r(true, "AZ", "a"),
        r(true, "AZ", "b"),
    ]);
    for n in &names {
        assert!(ok(n), "{}", n);
        assert!(
            !n.chars().any(|c| c.is_ascii_digit()) || n.contains("AZ2") || n.contains("Srv"),
            "{}",
            n
        );
    }
    assert_eq!(
        &names[..4],
        &[
            "Server.conf",
            "Iran.Server.conf",
            "Iran.Srv2.conf",
            "Iran.XX.conf"
        ]
    );
    assert_eq!(names[4], "Iran.Azerbaijan.conf");
    assert_eq!(names[5], "Iran.AZ2.conf");
    for i in 0..40 {
        let many: Vec<WgRoute> = (0..12)
            .map(|j| {
                r(
                    j % 2 == 0,
                    if i % 3 == 0 { "" } else { "LU" },
                    &format!("server-{}-{}", i, j),
                )
            })
            .collect();
        for n in wg_names(&many) {
            assert!(ok(&n), "{}", n);
        }
    }
}
