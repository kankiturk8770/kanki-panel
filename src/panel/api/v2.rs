//! The V2Ray configs of an account (Xray and Hysteria2): one list, in one order and by one name each, for the
//! subscription, the page, the bots and the app.
//!
//! By the country they leave to the internet from. In a country the ones straight to the server come first, then those
//! through a CDN, then those through an Iran server, numbered on: «🇸🇪 Sweden · 1», «🇸🇪 Sweden · 2»,
//! «🇸🇪 Sweden · 3 (🇮🇷 Tunnel)». The straight ones keep their numbers when a tunnel comes or goes.
use super::*;

/// How a config reaches its server, in the order they are listed
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Via {
    Direct,
    Cdn,
    Tunnel,
}

impl Via {
    /// The app's word for it
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Via::Direct => "direct",
            Via::Cdn => "cdn",
            Via::Tunnel => "tunnel",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Core {
    Xray,
    Hy2,
}

/// One V2Ray config of an account
#[derive(Clone, Debug)]
pub(crate) struct V2Conf {
    pub core: Core,
    /// where it is: a server's entry in the subscription data (Hysteria2: the node's id, with `TUNNEL_SUFFIX` for the
    /// copy through the tunnel), a server's id (Xray)
    pub server: String,
    pub via: Via,
    /// the same for an inbound's straight link and its copies, so the app shows them on one row
    pub group: String,
    /// exit country code in capitals ("" = not known yet)
    pub cc: String,
    /// its number among the configs of its country, and the admin's own name for the address it goes through
    /// ("" = none): two parts of `name`, for a page that says them in its own words
    pub n: usize,
    pub note: String,
    pub name: String,
    pub link: String,
}

/// A config that has no number yet
struct Found {
    /// where it leaves to the internet, as its name says it
    place: String,
    /// the admin's own name for the address it goes through ("" = none)
    note: String,
    conf: V2Conf,
}

/// English name of a country code ("" when it is not in the list)
fn country(cc: &str) -> &'static str {
    const C: &[(&str, &str)] = &[
        ("DE", "Germany"),
        ("SE", "Sweden"),
        ("GB", "England"),
        ("NL", "Netherlands"),
        ("FI", "Finland"),
        ("FR", "France"),
        ("TR", "Turkey"),
        ("US", "USA"),
        ("CA", "Canada"),
        ("AE", "UAE"),
        ("AM", "Armenia"),
        ("GE", "Georgia"),
        ("AZ", "Azerbaijan"),
        ("RU", "Russia"),
        ("PL", "Poland"),
        ("AT", "Austria"),
        ("CH", "Switzerland"),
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
        ("SA", "Saudi Arabia"),
        ("BH", "Bahrain"),
        ("OM", "Oman"),
        ("IQ", "Iraq"),
        ("IN", "India"),
        ("SG", "Singapore"),
        ("JP", "Japan"),
        ("HK", "Hong Kong"),
        ("KR", "Korea"),
        ("AU", "Australia"),
        ("IR", "Iran"),
        ("LU", "Luxembourg"),
        ("IS", "Iceland"),
        ("SK", "Slovakia"),
        ("SI", "Slovenia"),
        ("HR", "Croatia"),
        ("AL", "Albania"),
        ("MK", "North Macedonia"),
    ];
    let c = cc.trim().to_ascii_uppercase();
    C.iter().find(|x| x.0 == c).map(|x| x.1).unwrap_or("")
}

/// «🇸🇪 Sweden»; the server's own name while its country is not known
fn place(cc: &str, server: &str) -> String {
    let land = match country(cc) {
        "" => server.trim(),
        c => c,
    };
    format!("{} {}", crate::amnezia::flag(cc), land)
        .trim()
        .to_string()
}

/// Every V2Ray config of an account, named and in order; none for an account that is not active
pub(crate) fn v2_confs(app: &App, u: &User) -> Vec<V2Conf> {
    if !u.active() {
        return vec![];
    }
    let names = crate::agents::server_names(app);
    let server_name = |sid: &str| match sid {
        "local" => Some(crate::agents::local_name(app)),
        _ => names.get(sid).cloned(),
    };
    let mut found: Vec<Found> = vec![];
    for m in crate::xray::panel::links_meta(app, u) {
        let cc = crate::exitgeo::cc(app, &crate::exitgeo::xray_key(&m.server)).to_ascii_uppercase();
        let server = server_name(&m.server).unwrap_or_else(|| m.server.clone());
        found.push(Found {
            place: place(&cc, &server),
            note: m.note,
            conf: V2Conf {
                core: Core::Xray,
                server: m.server,
                via: m.via,
                group: m.group,
                cc,
                n: 0,
                note: String::new(),
                name: String::new(),
                link: m.link,
            },
        });
    }
    for n in user_nodes(app, u) {
        let cc = crate::exitgeo::cc(app, &n.id).to_ascii_uppercase();
        let server = server_name(&crate::twin::sid_of_node(app, &n.id));
        let place = place(&cc, &server.unwrap_or_else(|| n.name.clone()));
        let mut add = |entry: String, via: Via, link: Option<String>| {
            found.extend(link.map(|link| Found {
                place: place.clone(),
                note: String::new(),
                conf: V2Conf {
                    core: Core::Hy2,
                    server: entry,
                    via,
                    group: format!("hy2:{}", n.id),
                    cc: cc.clone(),
                    n: 0,
                    note: String::new(),
                    name: String::new(),
                    link,
                },
            }));
        };
        let own = if crate::direct::through_tunnel(app, &n) {
            Via::Tunnel
        } else {
            Via::Direct
        };
        add(n.id.clone(), own, hy2_link(app, u, &n, None));
        if twin_protos(app, u, &n).contains(&"hysteria2") {
            if let Some(tw) = crate::twin::of_node_core(app, &n, "hy2") {
                let link = hy2_link(app, u, &n, Some(&tw));
                add(format!("{}{}", n.id, TUNNEL_SUFFIX), Via::Tunnel, link);
            }
        }
    }
    numbered(found)
}

/// Puts the configs in order and gives each its name
fn numbered(found: Vec<Found>) -> Vec<V2Conf> {
    // the countries in the order they first come
    let mut places: Vec<(String, Vec<Found>)> = vec![];
    for f in found {
        match places.iter_mut().find(|p| p.0 == f.place) {
            Some(p) => p.1.push(f),
            None => places.push((f.place.clone(), vec![f])),
        }
    }
    let mut out = vec![];
    for (place, mut list) in places {
        list.sort_by_key(|f| f.conf.via);
        for (i, f) in list.into_iter().enumerate() {
            let way = match f.conf.via {
                Via::Tunnel => format!(" ({} Tunnel)", crate::amnezia::flag("IR")),
                _ if !f.note.is_empty() => format!(" ({})", f.note),
                Via::Cdn => " (CDN)".to_string(),
                Via::Direct => String::new(),
            };
            let name = format!("{} · {}{}", place, i + 1, way);
            out.push(V2Conf {
                link: crate::xray::panel::with_name(&f.conf.link, &name),
                n: i + 1,
                note: f.note,
                name,
                ..f.conf
            });
        }
    }
    out
}

/// The links of the combined subscription
pub(crate) fn v2_links(app: &App, u: &User) -> Vec<String> {
    v2_confs(app, u).into_iter().map(|c| c.link).collect()
}

/// The Xray configs of an account alone, by the names they have beside its Hysteria2 ones
pub(crate) fn xray_confs(app: &App, u: &User) -> Vec<V2Conf> {
    let mut v = v2_confs(app, u);
    v.retain(|c| c.core == Core::Xray);
    v
}

/// The Hysteria2 link of one entry of the subscription data (a node's id, or its copy through the tunnel)
pub(super) fn hy2_of<'a>(confs: &'a [V2Conf], entry: &str) -> Option<&'a str> {
    confs
        .iter()
        .find(|c| c.core == Core::Hy2 && c.server == entry)
        .map(|c| c.link.as_str())
}

/// The Xray links for the app: each with where its traffic leaves to the internet (exit_cc, exit_city, exit_lat,
/// exit_lon), so it is on the map before the first connect, and `via` and `group`, which put it in its tunnel or direct
/// cell and the ones of one inbound on one row. Null = no Xray
pub(crate) fn xray_info(app: &App, confs: &[V2Conf]) -> Value {
    let v: Vec<Value> = confs
        .iter()
        .filter(|c| c.core == Core::Xray)
        .map(|c| {
            let mut x =
                json!({ "name": c.name, "link": c.link, "via": c.via.as_str(), "group": c.group });
            let exit = crate::exitgeo::fields(app, &crate::exitgeo::xray_key(&c.server));
            if let (Some(o), Some(e)) = (x.as_object_mut(), exit.as_object()) {
                o.extend(e.clone());
            }
            x
        })
        .collect();
    if v.is_empty() {
        Value::Null
    } else {
        json!(v)
    }
}
