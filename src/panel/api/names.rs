//! The file name of a WireGuard / AmneziaWG config, short enough for every app and telling where it goes
use super::*;

pub(super) const NAME_ERR: &str = "name: English letters and digits only, 3-12 characters, starting with a letter (like mahtab87)";

/// File name of a WireGuard / AmneziaWG config. Both apps use the file name as the tunnel name and refuse
/// a name longer than 15 characters or with characters other than letters, digits and _ = + . -
/// (the import fails with "Invalid name"). 3.77: the name says where the config leaves to the internet and how it
/// gets there, never an address: `Germany.conf` straight, `Iran.Germany.conf` through the Iran tunnel; a long
/// country name is its code (`NL`, `UK`), and a second config of the same route gets a number (`Iran.DE2.conf`).
/// 4.1: a config only the Amnezia apps open says so (`Amz.DE.conf`, `Amz.Iran.DE.conf`): in the plain WireGuard app it
/// never connects.
/// `tunnel`: the copy through the server's tunnel.
pub fn conf_file_name_via(app: &App, u: &User, n: &Node, proto: &str, tunnel: bool) -> String {
    let nodes = user_nodes(app, u);
    // every WireGuard / AmneziaWG config of this account, in one fixed order, so each file always gets the same name
    let mut keys: Vec<(String, bool, &'static str)> = vec![];
    let mut routes: Vec<WgRoute> = vec![];
    for x in &nodes {
        for t in [false, true] {
            let has = if t {
                twin_protos(app, u, x)
            } else {
                node_protos(app, u, x)
            };
            for p in ["wireguard", "amneziawg"] {
                if has.contains(&p) {
                    keys.push((x.id.clone(), t, p));
                    routes.push(wg_route(app, x, t, p));
                }
            }
        }
    }
    let want = (n.id.as_str(), tunnel, proto);
    match keys.iter().position(|k| (k.0.as_str(), k.1, k.2) == want) {
        Some(i) => wg_names(&routes).swap_remove(i),
        None => wg_names(&[wg_route(app, n, tunnel, proto)]).swap_remove(0),
    }
}

/// Where one config leaves to the internet and whether it gets there through Iran
#[derive(Clone, Debug, PartialEq)]
pub struct WgRoute {
    pub iran: bool,
    /// the exit's country code ("" while unknown)
    pub cc: String,
    /// AmneziaWG: opens only in the Amnezia apps
    pub awg: bool,
}

pub(super) fn wg_route(app: &App, n: &Node, tunnel: bool, proto: &str) -> WgRoute {
    WgRoute {
        awg: proto == "amneziawg",
        iran: tunnel || crate::direct::through_tunnel(app, n),
        cc: crate::exitgeo::cc(app, &n.id),
    }
}

/// English country names that fit a WireGuard tunnel name (≤ 10 letters, so «Iran.» still fits); every other
/// known country goes by its code
pub(super) fn wg_country(cc: &str) -> Option<&'static str> {
    const C: &[(&str, &str)] = &[
        ("DE", "Germany"),
        ("SE", "Sweden"),
        ("TR", "Turkey"),
        ("FI", "Finland"),
        ("FR", "France"),
        ("US", "USA"),
        ("CA", "Canada"),
        ("AE", "UAE"),
        ("AM", "Armenia"),
        ("GE", "Georgia"),
        ("AZ", "Azerbaijan"),
        ("RU", "Russia"),
        ("PL", "Poland"),
        ("AT", "Austria"),
        ("IT", "Italy"),
        ("ES", "Spain"),
        ("PT", "Portugal"),
        ("NO", "Norway"),
        ("DK", "Denmark"),
        ("BE", "Belgium"),
        ("IE", "Ireland"),
        ("CZ", "Czechia"),
        ("RO", "Romania"),
        ("BG", "Bulgaria"),
        ("HU", "Hungary"),
        ("GR", "Greece"),
        ("CY", "Cyprus"),
        ("LT", "Lithuania"),
        ("LV", "Latvia"),
        ("EE", "Estonia"),
        ("UA", "Ukraine"),
        ("MD", "Moldova"),
        ("RS", "Serbia"),
        ("KZ", "Kazakhstan"),
        ("QA", "Qatar"),
        ("BH", "Bahrain"),
        ("OM", "Oman"),
        ("IQ", "Iraq"),
        ("IN", "India"),
        ("SG", "Singapore"),
        ("JP", "Japan"),
        ("KR", "Korea"),
        ("AU", "Australia"),
        ("IR", "Iran"),
        ("LU", "Luxembourg"),
        ("IS", "Iceland"),
        ("SK", "Slovakia"),
        ("SI", "Slovenia"),
        ("HR", "Croatia"),
        ("AL", "Albania"),
        ("HK", "HongKong"),
    ];
    let c = cc.trim().to_ascii_uppercase();
    C.iter().find(|x| x.0 == c).map(|x| x.1)
}

/// The short code of a country in a file name: UK for Great Britain (what people write), else the ISO code
pub(super) fn wg_code(cc: &str) -> String {
    let c = cc.trim().to_ascii_uppercase();
    if c == "GB" {
        "UK".into()
    } else {
        c
    }
}

/// The file names of a list of configs (same order): `<Country>` or `Iran.<Country>`, a repeat of a route
/// `<CODE><n>` / `Iran.<CODE><n>`, an AmneziaWG one always `Amz.` and the code; every stem matches `^[a-zA-Z0-9_.-]{1,15}$` and holds no address.
pub fn wg_names(routes: &[WgRoute]) -> Vec<String> {
    let mut seen: Vec<(bool, bool, String)> = vec![];
    routes
        .iter()
        .map(|r| {
            let cc = r.cc.trim().to_ascii_uppercase();
            let known = cc.len() == 2 && cc.chars().all(|c| c.is_ascii_uppercase());
            // a server whose exit is not known yet is «Server» (its own name may be an address)
            let (full, code) = if known {
                (
                    wg_country(&cc)
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| wg_code(&cc)),
                    wg_code(&cc),
                )
            } else {
                ("Server".to_string(), "Srv".to_string())
            };
            let key = (r.awg, r.iran, if known { cc.clone() } else { full.clone() });
            let n = seen.iter().filter(|k| **k == key).count() + 1;
            seen.push(key);
            let stem = match (n, r.awg) {
                (1, false) => full,
                (1, true) => code,
                _ => format!("{}{}", code, n),
            };
            let stem = if r.iran {
                format!("Iran.{}", stem)
            } else {
                stem
            };
            let stem = if r.awg { format!("Amz.{}", stem) } else { stem };
            let stem: String = stem
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || "_.-".contains(*c))
                .take(15)
                .collect();
            format!("{}.conf", stem.trim_end_matches('.'))
        })
        .collect()
}
