//! Web: management API, subscription page, client configs, node agent, Hysteria2 auth
use crate::db::{Node, User};
use crate::guard;
use crate::sync::{self, SyncReq};
use crate::util::{self, esc, iso, now, pct, rand_token, valid_cfg_name};
use crate::App;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

type St = State<Arc<App>>;

pub fn err(code: StatusCode, msg: &str) -> Response {
    (code, Json(json!({ "error": msg }))).into_response()
}

pub(crate) fn spawn_sync(app: &Arc<App>) {
    // many changes in a row (bulk edits, a script on the API) need one more round, not one each: a round
    // already waiting reads the database when it starts, so it carries every change made before that
    static WAITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if WAITING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let a = app.clone();
    tokio::spawn(async move {
        // wait for a running round to end, then take the changes from here on
        drop(a.sync_lock.lock().await);
        WAITING.store(false, std::sync::atomic::Ordering::SeqCst);
        sync::sync_all(&a).await
    });
}

/// Public panel origin used in subscription links
pub fn origin(app: &App) -> String {
    // a separate subscription domain set up by the panel itself (Caddy + its own SSL) wins
    let sd = app.db.get("sub_domain");
    if !sd.trim().is_empty() {
        return format!("https://{}", sd.trim());
    }
    let base = app.db.get("sub_base");
    if !base.trim().is_empty() {
        return base.trim().trim_end_matches('/').to_string();
    }
    let domain = app.env.get("DOMAIN").cloned().unwrap_or_default();
    match app
        .env
        .get("HTTPS_PORT")
        .map(|s| s.trim())
        .filter(|p| !p.is_empty() && *p != "443")
    {
        Some(p) => format!("https://{}:{}", domain, p),
        None => format!("https://{}", domain),
    }
}

/// Base of the subscription links: the Iran server when it serves them, otherwise `origin`
pub fn sub_origin(app: &App) -> String {
    crate::subiran::origin(app).unwrap_or_else(|| origin(app))
}

/// Public host users connect to on the main server (settings > env ENDPOINT > env DOMAIN)
pub fn panel_endpoint(app: &App) -> String {
    let s = app.db.get("endpoint");
    if !s.trim().is_empty() {
        return s.trim().to_string();
    }
    app.env
        .get("ENDPOINT")
        .cloned()
        .filter(|s| !s.is_empty())
        .or_else(|| app.env.get("DOMAIN").cloned())
        .unwrap_or_default()
}

pub fn endpoint(app: &App, n: &Node) -> String {
    if n.endpoint_mode == "panel" || n.endpoint.trim().is_empty() {
        panel_endpoint(app)
    } else {
        n.endpoint.trim().to_string()
    }
}

const NAME_ERR: &str = "name: English letters and digits only, 3-12 characters, starting with a letter (like mahtab87)";

/// File name of a WireGuard / AmneziaWG config. Both apps use the file name as the tunnel name and refuse
/// a name longer than 15 characters or with characters other than letters, digits and _ = + . -
/// (the import fails with "Invalid name"). 3.77: the name says where the config leaves to the internet and how it
/// gets there, never an address: `Germany.conf` straight, `Iran.Germany.conf` through the Iran tunnel; a long
/// country name is its code (`NL`, `UK`), and a second config of the same route gets a number (`Iran.DE2.conf`).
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
                    routes.push(wg_route(app, x, t));
                }
            }
        }
    }
    let want = (n.id.as_str(), tunnel, proto);
    match keys.iter().position(|k| (k.0.as_str(), k.1, k.2) == want) {
        Some(i) => wg_names(&routes).swap_remove(i),
        None => wg_names(&[wg_route(app, n, tunnel)]).swap_remove(0),
    }
}

/// Where one config leaves to the internet and whether it gets there through Iran
#[derive(Clone, Debug, PartialEq)]
pub struct WgRoute {
    pub iran: bool,
    /// the exit's country code ("" while unknown)
    pub cc: String,
}

fn wg_route(app: &App, n: &Node, tunnel: bool) -> WgRoute {
    WgRoute {
        iran: tunnel || crate::direct::through_tunnel(app, n),
        cc: crate::exitgeo::cc(app, &n.id),
    }
}

/// English country names that fit a WireGuard tunnel name (≤ 10 letters, so «Iran.» still fits); every other
/// known country goes by its code
fn wg_country(cc: &str) -> Option<&'static str> {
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
fn wg_code(cc: &str) -> String {
    let c = cc.trim().to_ascii_uppercase();
    if c == "GB" {
        "UK".into()
    } else {
        c
    }
}

/// The file names of a list of configs (same order): `<Country>` or `Iran.<Country>`, a repeat of a route
/// `<CODE><n>` / `Iran.<CODE><n>`; every stem matches `^[a-zA-Z0-9_.-]{1,15}$` and holds no address.
pub fn wg_names(routes: &[WgRoute]) -> Vec<String> {
    let mut seen: Vec<(bool, String)> = vec![];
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
            let key = (r.iran, if known { cc.clone() } else { full.clone() });
            let n = seen.iter().filter(|k| **k == key).count() + 1;
            seen.push(key);
            let stem = if n == 1 {
                full
            } else {
                format!("{}{}", code, n)
            };
            let stem = if r.iran {
                format!("Iran.{}", stem)
            } else {
                stem
            };
            let stem: String = stem
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || "_.-".contains(*c))
                .take(15)
                .collect();
            format!("{}.conf", stem.trim_end_matches('.'))
        })
        .collect()
}

#[cfg(test)]
mod conf_name_tests {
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
}

pub fn valid_username(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 40
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
}

/// The panel page with the version on every script it loads (`/assets/kanki-panel.js?v=3.17.1`): a cache in
/// front of the panel (Cloudflare caches .js by itself) then never hands out an old copy of one of them next
/// to new ones, which drew the old look after an update.
fn gzip(b: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    let _ = e.write_all(b);
    e.finish().unwrap_or_default()
}

/// The panel's script: the parts in assets/panel/js, joined in the order of their numbers into one file
/// (each part is a slice of the one script, so a function of a later part may use one of an earlier part)
pub const PANEL_JS: &str = concat!(
    include_str!("../../assets/panel/js/01-vpn-and-user-form.js"),
    include_str!("../../assets/panel/js/02-components.js"),
    include_str!("../../assets/panel/js/03-xray.js"),
    include_str!("../../assets/panel/js/08-translations.js"),
    include_str!("../../assets/panel/js/09-base-login-shell.js"),
    include_str!("../../assets/panel/js/10-dashboard-users-servers-settings.js"),
    include_str!("../../assets/panel/js/11-bot-chat-traffic-ports.js"),
    include_str!("../../assets/panel/js/12-tunnels.js"),
    include_str!("../../assets/panel/js/13-menu.js"),
    include_str!("../../assets/panel/js/14-servers.js"),
    include_str!("../../assets/panel/js/16-vpn-services.js"),
    include_str!("../../assets/panel/js/17-look-map-menu.js"),
    // the start code stays last
    include_str!("../../assets/panel/js/18-start.js")
);

/// 3.79: the media of the binary (the logo loop, its poster, the ambient music): one byte range when asked (Safari and
/// the Telegram WebView on iOS play a video only through ranges), the whole file otherwise, 416 for a range past the
/// end; a week in every cache (`immutable`: a new file comes with a new version of the binary and a new page).
pub(crate) fn media(h: &HeaderMap, body: &'static [u8], ctype: &'static str) -> Response {
    let len = body.len();
    // one byte range is served; several ranges or another unit get the whole file (RFC 9110 lets a server ignore them)
    let asked = h
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| v.starts_with("bytes=") && !v.contains(','));
    let (status, part, range) = match asked.map(|v| byte_range(v, len)) {
        None => (StatusCode::OK, body, None),
        Some(Some((a, b))) => (
            StatusCode::PARTIAL_CONTENT,
            &body[a..=b],
            Some(format!("bytes {}-{}/{}", a, b, len)),
        ),
        Some(None) => (
            StatusCode::RANGE_NOT_SATISFIABLE,
            &body[..0],
            Some(format!("bytes */{}", len)),
        ),
    };
    let mut r = (status, part).into_response();
    let hs = r.headers_mut();
    hs.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static(ctype),
    );
    hs.insert(
        header::ACCEPT_RANGES,
        header::HeaderValue::from_static("bytes"),
    );
    hs.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("public, max-age=604800, immutable"),
    );
    if let Some(v) = range.and_then(|v| header::HeaderValue::from_str(&v).ok()) {
        hs.insert(header::CONTENT_RANGE, v);
    }
    r
}

/// One `bytes=a-b`, `bytes=a-` or `bytes=-n` range of a body of `len` bytes, inclusive and inside it; None when it
/// cannot be served (a unit other than bytes, a start past the end, an end before the start, a number too long)
pub(crate) fn byte_range(v: &str, len: usize) -> Option<(usize, usize)> {
    let (a, b) = v.strip_prefix("bytes=")?.split_once('-')?;
    let (a, b) = (a.trim(), b.trim());
    if len == 0 || a.len() > 15 || b.len() > 15 {
        return None;
    }
    if a.is_empty() {
        let n: usize = b.parse().ok().filter(|n| *n > 0)?;
        return Some((len.saturating_sub(n), len - 1));
    }
    let s: usize = a.parse().ok().filter(|s| *s < len)?;
    let e = if b.is_empty() {
        len - 1
    } else {
        b.parse::<usize>().ok()?.min(len - 1)
    };
    (e >= s).then_some((s, e))
}

/// The gzipped copy when the browser takes gzip, else the plain one
fn maybe_gzip(
    h: &HeaderMap,
    plain: &'static [u8],
    gz: &'static [u8],
    ctype: &'static str,
    cache: &'static str,
    deny_frame: bool,
) -> Response {
    let takes = h
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.contains("gzip"))
        .unwrap_or(false);
    let mut r = if takes && !gz.is_empty() {
        ([(header::CONTENT_ENCODING, "gzip")], gz).into_response()
    } else {
        plain.into_response()
    };
    let hs = r.headers_mut();
    hs.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static(ctype),
    );
    hs.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static(cache),
    );
    hs.insert(
        header::VARY,
        header::HeaderValue::from_static("Accept-Encoding"),
    );
    if deny_frame {
        hs.insert(
            header::X_FRAME_OPTIONS,
            header::HeaderValue::from_static("DENY"),
        );
    }
    r
}

fn admin_page() -> &'static str {
    static PAGE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PAGE.get_or_init(|| {
        versioned(
            include_str!("../../assets/panel/index.html"),
            crate::VERSION,
        )
    })
}

fn versioned(html: &str, v: &str) -> String {
    let mut out = String::with_capacity(html.len() + 512);
    let mut rest = html;
    // the next src="/assets/… or href="/assets/…
    let next = |r: &str| {
        [
            r.find("src=\"/assets/").map(|i| (i, 5)),
            r.find("href=\"/assets/").map(|i| (i, 6)),
        ]
        .into_iter()
        .flatten()
        .min()
    };
    while let Some((i, skip)) = next(rest) {
        let (head, tail) = rest.split_at(i);
        out.push_str(head);
        let end = tail[skip..]
            .find('"')
            .map(|e| e + skip)
            .unwrap_or(tail.len());
        out.push_str(&tail[..end]);
        if !tail[..end].contains('?') {
            out.push_str("?v=");
            out.push_str(v);
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod leftover_tests {
    use super::{leftover_round, leftovers, save_leftovers, Leftover, LEFTOVER_TTL};

    /// 3.85: a deleted node given up on leaves no certificate pin behind; one whose address a new node took keeps
    /// the address's pin (the new node's) and loses only its own id's
    #[tokio::test]
    async fn an_expired_leftover_takes_its_pins_along() {
        let data = std::env::temp_dir().join(format!("kanki-pins-{}", crate::util::rand_token(8)));
        let app = crate::test_app_env(&[("DATA_DIR", &data.to_string_lossy())]);
        let dir = data.join("nodepins");
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let pin = |k: &str| app.node_pin_file(k);
        for k in [
            "old",
            "https://10.9.9.9:2096",
            "gone2",
            "https://10.8.8.8:2096",
        ] {
            assert!(std::fs::write(pin(k), b"x").is_ok());
        }
        assert!(app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token) VALUES('new','new','https://10.8.8.8:2096','','t')", &[]).is_ok());
        let at = crate::util::now() - LEFTOVER_TTL - 5;
        let l = |id: &str, a: &str| Leftover {
            id: id.into(),
            name: id.into(),
            address: a.into(),
            token: "t".into(),
            insecure: true,
            at,
        };
        save_leftovers(
            &app,
            &[
                l("old", "https://10.9.9.9:2096"),
                l("gone2", "https://10.8.8.8:2096"),
            ],
        );
        leftover_round(&app).await;
        assert!(leftovers(&app).is_empty());
        assert!(
            !pin("old").exists() && !pin("https://10.9.9.9:2096").exists(),
            "the expired node's pins are gone"
        );
        assert!(!pin("gone2").exists(), "the old id's pin is gone");
        assert!(
            pin("https://10.8.8.8:2096").exists(),
            "the address's pin belongs to the node added again"
        );
        assert!(std::fs::remove_dir_all(&data).is_ok());
    }
}

#[cfg(test)]
mod host_tests {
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
}

#[cfg(test)]
mod versioned_tests {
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
}

pub fn user_json(app: &App, u: &User) -> Value {
    json!({
        "id": u.id, "username": u.username, "subscription_id": u.code, "code": u.sub_code(),
        "link": format!("{}/sub/{}", sub_origin(app), u.sub_code()),
        "traffic_limit_gb": u.limit_gb, "traffic_used_gb": (u.used_gb() * 100.0).round() / 100.0, "used_bytes": u.used_bytes,
        "expires_at": iso(u.expires_at), "expires_ts": u.expires_at,
        "max_connections": u.max_conn, "online_connections": u.online, "enabled": u.enabled,
        "status": u.status(), "protocols": u.protocols, "nodes": u.nodes, "notes": u.notes, "tier": u.tier().as_str(), "strict": u.strict,
        "tg_id": u.tg_id, "created_at": iso(u.created_at), "last_seen_at": iso(u.last_seen), "last_seen_ts": u.last_seen,
        // connected right now: [{ "p": protocol, "s": server }]
        "live": crate::live::of(app, u.id),
        "after_limit": crate::sync::after_limit_of(app, u.id),
        // devices and apps that read the subscription: [{ id, kanki, kind: pc | mobile, app, ip, first, last }]
        "devices": crate::devices::of(app, u.id),
    })
}

// ============================================================ routes

/// The admin page's Content-Security-Policy (3.68): only this panel's own script, styles, fonts and API; no
/// frames, plugins or other origins. (The panel's markup still has inline handlers, hence 'unsafe-inline'.)
pub const ADMIN_CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'";
/// 3.79: the browser's subscription page (`assets/sub/sub.html`): its own inline script and styles, its own font, the
/// logo loop and its poster, the ambient music and the QR image of its own origin; nothing from elsewhere, never framed
pub const SUB_CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self'; font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'";
/// Every SVG answer (QR codes) is a sandboxed document: a script inside one can never run on the panel's origin
pub const SVG_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";

/// Headers every answer of the panel gets (3.68): the CSP of the admin page and of SVG images, nosniff, and
/// `no-store` on every subscription answer that did not set its own caching
async fn security_headers(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let path = req.uri().path().to_string();
    let mut r = next.run(req).await;
    let svg = r
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.starts_with("image/svg"))
        .unwrap_or(false);
    let h = r.headers_mut();
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    if svg {
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            header::HeaderValue::from_static(SVG_CSP),
        );
    } else if path == "/admin" {
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            header::HeaderValue::from_static(ADMIN_CSP),
        );
        h.insert(
            header::X_FRAME_OPTIONS,
            header::HeaderValue::from_static("DENY"),
        );
    }
    if path.starts_with("/sub/") && !h.contains_key(header::CACHE_CONTROL) {
        h.insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        );
    }
    r
}

pub fn master_router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(|| async { Redirect::to("/admin") }))
        .route(
            "/admin",
            get(|h: HeaderMap| async move {
                static GZ: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
                let gz = GZ.get_or_init(|| gzip(admin_page().as_bytes()));
                maybe_gzip(
                    &h,
                    admin_page().as_bytes(),
                    gz,
                    "text/html; charset=utf-8",
                    "no-store",
                    true,
                )
            }),
        )
        // Vazirmatn (SIL Open Font License), shared by the panel and the subscription page
        .route(
            "/assets/vazirmatn.woff",
            get(|| async {
                (
                    [
                        (header::CONTENT_TYPE, "font/woff"),
                        (header::CACHE_CONTROL, "public, max-age=2592000, immutable"),
                    ],
                    &include_bytes!("../../assets/fonts/vazirmatn.woff")[..],
                )
            }),
        )
        // 3.80: the crisp static K shield (256 px WebP, replaces the 3.79 video loop and its poster) and the ambient
        // music of the mini app and the subscription page — all inside the binary
        .route(
            "/assets/kanki-logo.webp",
            get(|h: HeaderMap| async move {
                media(
                    &h,
                    include_bytes!("../../assets/sub/kanki-logo.webp"),
                    "image/webp",
                )
            }),
        )
        // the music, the beat, the motes and the logo's lifecycle of both pages; asked with ?v=<version>
        .route(
            "/assets/kanki-fx.js",
            get(|h: HeaderMap| async move {
                static GZ: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
                let js = include_str!("../../assets/fx/kanki-fx.js").as_bytes();
                maybe_gzip(
                    &h,
                    js,
                    GZ.get_or_init(|| gzip(js)),
                    "application/javascript; charset=utf-8",
                    "public, max-age=31536000, immutable",
                    false,
                )
            }),
        )
        .route(
            "/assets/kanki-ambient.mp3",
            get(|h: HeaderMap| async move {
                media(
                    &h,
                    include_bytes!("../../assets/audio/kanki-ambient.mp3"),
                    "audio/mpeg",
                )
            }),
        )
        // the look of the panel, out of the page so a phone keeps it until the next update (?v=<version>)
        .route(
            "/assets/kanki-panel.css",
            get(|h: HeaderMap| async move {
                static GZ: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
                let css = include_str!("../../assets/panel/panel.css").as_bytes();
                maybe_gzip(
                    &h,
                    css,
                    GZ.get_or_init(|| gzip(css)),
                    "text/css; charset=utf-8",
                    "public, max-age=31536000, immutable",
                    false,
                )
            }),
        )
        // the page asks for it with ?v=<version>, so a phone keeps it until the next update
        .route(
            "/assets/kanki-panel.js",
            get(|h: HeaderMap| async move {
                static GZ: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
                let js = PANEL_JS.as_bytes();
                maybe_gzip(
                    &h,
                    js,
                    GZ.get_or_init(|| gzip(js)),
                    "application/javascript; charset=utf-8",
                    "public, max-age=31536000, immutable",
                    false,
                )
            }),
        )
        .route("/api/overview", get(overview))
        .route("/api/users", get(users_list).post(users_create))
        .route(
            "/api/users/:id",
            axum::routing::put(users_update).delete(users_delete),
        )
        .route("/api/users/:id/:action", post(users_action))
        .route("/api/users/:id/amnezia/:platform", get(users_amnezia))
        .route("/api/trials", get(trials_list))
        .route("/api/trials/:id", axum::routing::delete(trials_delete))
        .route("/api/nodes", get(nodes_list).post(nodes_add))
        .route("/api/mtu", get(mtu_report))
        .route(
            "/api/nodes/:id",
            axum::routing::put(nodes_edit).delete(nodes_delete),
        )
        .route("/api/nodes/:id/:action", post(nodes_action))
        .route("/api/protocols/:proto/:action", post(proto_all))
        .route("/api/node-join", post(node_join_token))
        .route("/join/register", post(node_join_register))
        .route("/api/settings", get(settings_get).put(settings_put))
        .route("/api/settings/apply-endpoint", post(apply_endpoint_all))
        .route(
            "/api/app-msg",
            get(app_msg_get).put(app_msg_put).delete(app_msg_delete),
        )
        .route("/api/plans", get(plans_list).post(plans_add))
        .route("/api/plans/bulk", post(plans_bulk))
        .route("/api/plans/standard", post(plans_standard))
        .route("/api/plans/category", axum::routing::put(plans_cat_rename))
        .route(
            "/api/plans/:id",
            axum::routing::delete(plans_delete).put(plans_update),
        )
        .route("/api/sync", post(force_sync))
        .route("/sub/:code", get(sub_page))
        .route("/sub/:code/raw", get(sub_raw))
        .route("/sub/:code/json", get(sub_json))
        .route("/sub/:code/xray", get(sub_xray))
        .route("/sub/:code/xjson", get(sub_xray_json))
        .route("/sub/:code/v2", get(sub_v2))
        .route("/sub/:code/xqr/:i", get(sub_xray_qr))
        .route("/sub/:code/xl/:i", get(sub_xray_link))
        .route("/sub/:code/v2qr", get(sub_v2_qr))
        .route("/sub/:code/v2c/:i", get(sub_v2_country))
        .route("/sub/:code/v2all", get(sub_v2_all))
        .route("/sub/:code/qr", get(sub_link_qr))
        .route("/sub/:code/amnezia/:platform", get(sub_amnezia))
        // the same without the code in the URL (3.65, `sublink`): a hashed link, or the code in a header
        .route("/sub/h/:hash", get(sub_hashed))
        .route("/sub/h/:hash/:kind", get(sub_hashed_kind))
        .route("/sub/me", get(sub_header))
        .route("/sub/me/:kind", get(sub_header_kind))
        .route("/api/config/:id/:proto", get(config_file))
        .route("/api/config/:id/:proto/:extra", get(config_file_extra))
        .route("/hy2/auth", post(hy2_auth))
        .merge(crate::auth::router())
        .merge(crate::miniapp::router())
        .merge(crate::appapi::router())
        .merge(crate::admin::router())
        .merge(crate::backup::router())
        .merge(crate::apps::router())
        .merge(crate::clientdl::router())
        .merge(crate::subdomain::router())
        .merge(crate::cdn::router())
        .merge(crate::subiran::router())
        .merge(crate::migrate::router())
        .merge(crate::srvtraffic::router())
        .merge(crate::servers::router())
        .merge(crate::domain::router())
        .merge(crate::channel::router())
        .merge(crate::agents::router())
        .merge(crate::tunnelapi::routes::router())
        .merge(crate::xray::panel::router())
        .layer(axum::middleware::from_fn_with_state(
            app.clone(),
            crate::auth::middleware,
        ))
        .layer(axum::middleware::from_fn(security_headers))
        // 2 MiB for every route: login, join and hy2/auth are open to strangers and must not make the
        // server buffer more. Only the backup upload gets a bigger limit (see backup::router).
        .layer(axum::extract::DefaultBodyLimit::max(2 * 1024 * 1024))
        .with_state(app)
}

pub fn node_router(app: Arc<App>) -> Router {
    // every /agent/ route takes only requests the panel signed with this node's token (3.65)
    let agent = Router::new()
        .route("/agent/info", get(agent_info))
        .route("/agent/sync", post(agent_sync))
        .route("/agent/repair", post(agent_repair))
        .route("/agent/update", post(agent_update))
        .route("/agent/ports", post(agent_ports))
        .route("/agent/remove", post(agent_remove))
        .route("/agent/setup-tunnel", post(agent_setup_tunnel))
        .route("/agent/domain", post(crate::domain::agent_domain))
        .route_layer(axum::middleware::from_fn_with_state(
            app.clone(),
            node_signed,
        ));
    Router::new()
        .merge(agent)
        // the Hysteria server of this machine (it cannot sign): loopback and its own key, see `hy2_auth`
        .route("/hy2/auth", post(hy2_auth))
        .layer(axum::extract::DefaultBodyLimit::max(NODE_BODY_MAX))
        .with_state(app)
}

/// The largest request a node takes (a sync carries every user of the panel)
const NODE_BODY_MAX: usize = 2 * 1024 * 1024;

/// A request to this node's agent must be signed by the panel with the node token (`sign`): an unsigned
/// one (the bare token of before 3.65 too), an old one, a changed one or one seen before is refused with
/// 401 before any handler runs.
async fn node_signed(
    State(app): St,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let want = app
        .env
        .get("NODE_TOKEN")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, NODE_BODY_MAX).await else {
        return err(StatusCode::PAYLOAD_TOO_LARGE, "request too large");
    };
    let path = parts
        .uri
        .path_and_query()
        .map(|p| p.as_str())
        .unwrap_or("/")
        .to_string();
    if let Err(r) = crate::sign::verify(
        &want,
        &parts.headers,
        parts.method.as_str(),
        &path,
        &bytes,
        now(),
    ) {
        return err(StatusCode::UNAUTHORIZED, r.text());
    }
    let nonce = crate::sign::nonce_of(&parts.headers);
    // 3.85.2: a body sealed by the panel (a node reached over plain http) is opened here, after its signature
    // checked out; its answer is then sealed the same way
    let mut parts = parts;
    let sealed = match parts
        .headers
        .get(crate::sign::ENC)
        .map(|v| v.to_str().unwrap_or(""))
    {
        None => false,
        Some(crate::sign::ENC_V1) => true,
        Some(_) => return err(StatusCode::BAD_REQUEST, "unknown body sealing"),
    };
    let bytes = if sealed {
        let Some(n) = nonce.as_deref() else {
            return err(StatusCode::BAD_REQUEST, "a sealed body needs a nonce");
        };
        let Some(plain) = crate::sign::open_body(&want, crate::sign::Way::Request, n, &bytes)
        else {
            return err(StatusCode::BAD_REQUEST, "the sealed body does not open");
        };
        parts.headers.remove(crate::sign::ENC);
        parts.headers.remove(axum::http::header::CONTENT_LENGTH);
        axum::body::Bytes::from(plain)
    } else {
        bytes
    };
    let res = next
        .run(axum::extract::Request::from_parts(
            parts,
            axum::body::Body::from(bytes),
        ))
        .await;
    // 3.69: the answer is signed too (the node's token, bound to the panel's request): a changed SyncResp or one
    // played back from before is refused by the panel
    let Some(nonce) = nonce else { return res };
    let (mut rp, body) = res.into_parts();
    let Ok(body) = axum::body::to_bytes(body, NODE_REPLY_MAX).await else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "answer too large");
    };
    let body = if sealed {
        let Some(b) = crate::sign::seal_body(&want, crate::sign::Way::Reply, &nonce, &body) else {
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the answer could not be sealed",
            );
        };
        rp.headers.remove(axum::http::header::CONTENT_LENGTH);
        if let Ok(v) = axum::http::HeaderValue::from_str(crate::sign::ENC_V1) {
            rp.headers.insert(crate::sign::ENC, v);
        }
        axum::body::Bytes::from(b)
    } else {
        body
    };
    for (k, v) in crate::sign::reply_headers(&want, &nonce, rp.status.as_u16(), &body) {
        if let Ok(v) = axum::http::HeaderValue::from_str(&v) {
            rp.headers.insert(k, v);
        }
    }
    Response::from_parts(rp, axum::body::Body::from(body))
}

/// The largest answer of a node's agent route that is signed (a sync answer is a few KB to a few MB)
const NODE_REPLY_MAX: usize = 64 << 20;

// ============================================================ overview

async fn overview(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "users:read");
    // 3.77: free trials (bot and app) are never counted with the customers; they have their own number
    let (trials, us): (Vec<User>, Vec<User>) = app.db.users().into_iter().partition(is_trial);
    let nodes = app.db.nodes();
    // toman: card, bank gateway, TON and Stars (each kept in toman); the dollar orders are not added in
    let sales = {
        let r = crate::bot::revenue(&app.db);
        (r.count, r.toman())
    };
    // 3.77.1: only orders that need the admin (a receipt to approve, a payment that came short or late); a purchase the
    // customer opened and never paid is not the admin's business (it is removed by itself, `appapi::sweep`)
    let pending: i64 = app.db.with(|c| {
        c.query_row(
            "SELECT COUNT(*) FROM orders WHERE status='pending'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0)
    });
    let mut protos: HashMap<&str, usize> = HashMap::new();
    for p in USER_PROTOS {
        protos.insert(p, us.iter().filter(|u| u.has_proto(p)).count());
    }
    // online: a VPN session, or Xray use right now
    let online = us
        .iter()
        .filter(|u| {
            u.online > 0
                || crate::live::of(&app, u.id)
                    .as_array()
                    .is_some_and(|a| !a.is_empty())
        })
        .count();
    Json(json!({
        "users": us.len(), "active": us.iter().filter(|u| u.active()).count(),
        "online": online, "offline": us.len() - online,
        "traffic_gb": (us.iter().map(|u| u.used_gb()).sum::<f64>() * 10.0).round() / 10.0,
        "expired": us.iter().filter(|u| u.enabled && (u.expired() || u.over_quota())).count(),
        "disabled": us.iter().filter(|u| !u.enabled).count(),
        "nodes": nodes.len(), "nodes_online": nodes.iter().filter(|n| n.online).count(),
        "sales": sales.0, "revenue": sales.1, "pending_orders": pending, "protocols": protos, "trials": trials.len(),
    })).into_response()
}

// ============================================================ users

/// A free trial (from the bot or the Kanki app): kept apart from the customers everywhere in the panel
pub fn is_trial(u: &User) -> bool {
    u.notes == "trial"
}

/// The customers: every account of every core in one list, never a free trial (those are under `/api/trials`)
async fn users_list(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "users:read");
    let v: Vec<Value> = app
        .db
        .users()
        .iter()
        .filter(|u| !is_trial(u))
        .map(|u| user_json(&app, u))
        .collect();
    Json(json!(v)).into_response()
}

/// GET /api/trials: the free trials alone, newest first, with where they came from (bot / app), the device's
/// hash (its first 12 characters, never the device id) and the seconds left
async fn trials_list(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "users:read");
    let devices: HashMap<i64, String> = app.db.with(|c| {
        let mut m = HashMap::new();
        if let Ok(mut st) = c.prepare("SELECT user_id, device_hash FROM app_trials") {
            if let Ok(it) = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            {
                m.extend(it.flatten());
            }
        }
        m
    });
    let t = now();
    let all = app.db.users();
    let mut list: Vec<&User> = all.iter().filter(|u| is_trial(u)).collect();
    list.sort_by_key(|u| std::cmp::Reverse(u.id));
    let v: Vec<Value> = list.into_iter().map(|u| {
        let dev = devices.get(&u.id).map(|d| d.chars().take(12).collect::<String>()).unwrap_or_default();
        json!({
            "id": u.id, "username": u.username, "source": if !dev.is_empty() { "app" } else if u.tg_id != 0 { "bot" } else { "panel" },
            "device": dev, "tg_id": u.tg_id, "quota_mb": (u.limit_gb * 1024.0).round(), "used_mb": (u.used_gb() * 1024.0 * 10.0).round() / 10.0,
            "expires_ts": u.expires_at, "left_s": if u.expires_at > 0 { (u.expires_at - t).max(0) } else { 0 },
            "status": u.status(), "online": u.online > 0 || crate::live::of(&app, u.id).as_array().is_some_and(|a| !a.is_empty()),
            "created_ts": u.created_at,
        })
    }).collect();
    let claimed: i64 = app.db.with(|c| {
        c.query_row("SELECT COUNT(*) FROM app_trials", [], |r| r.get(0))
            .unwrap_or(0)
    });
    Json(json!({ "trials": v, "devices_claimed": claimed })).into_response()
}

/// DELETE /api/trials/:id: removes one free trial now (a customer's account is never removed here)
async fn trials_delete(State(app): St, h: HeaderMap, Path(id): Path<i64>) -> Response {
    guard!(app, h, "users:write");
    match app.db.user(id) {
        Some(u) if is_trial(&u) => {
            if let Err(e) = delete_user(&app, id) {
                return err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("the trial was not removed: {}", e),
                );
            }
            let a = app.clone();
            tokio::spawn(async move { crate::sync::sync_all(&a).await });
            Json(json!({ "ok": true })).into_response()
        }
        Some(_) => err(StatusCode::CONFLICT, "not a trial"),
        None => err(StatusCode::NOT_FOUND, "trial"),
    }
}

fn list_or(v: &Value, def: &str) -> String {
    match v {
        Value::Array(a) => a
            .iter()
            .filter_map(|x| x.as_str())
            .collect::<Vec<_>>()
            .join(","),
        Value::String(s) => s.clone(),
        _ => def.to_string(),
    }
}

/// Every protocol an account can have (what the user form offers)
pub const USER_PROTOS: &[&str] = &["wg", "awg", "hy2", "xray"];

/// A typed protocol or server list as it may be saved: known names only, once each. An unknown one was
/// saved before and gave the user nothing there, without a word.
fn checked_lists(app: &App, protos: &str, nodes: &str) -> Result<(String, String), String> {
    let clean = |s: &str| -> Vec<String> {
        let mut v: Vec<String> = vec![];
        for x in s.split(',').map(|x| x.trim()).filter(|x| !x.is_empty()) {
            if !v.iter().any(|y| y == x) {
                v.push(x.to_string());
            }
        }
        v
    };
    let ps = clean(protos);
    if let Some(bad) = ps.iter().find(|p| !USER_PROTOS.contains(&p.as_str())) {
        return Err(format!("unknown protocol: {}", bad));
    }
    let mut ns = clean(nodes);
    if !ns.is_empty() {
        let all = app.db.nodes();
        if let Some(bad) = ns.iter().find(|n| !all.iter().any(|x| &x.id == *n)) {
            return Err(format!("unknown server: {}", bad));
        }
        // (3.58.1) a server whose VPN serves nobody (an Iran relay, the panel without VPN) is never given to a
        // user: it is left out of the list; a list of only such servers is refused (empty would mean "all")
        let serving = |id: &String| all.iter().any(|x| &x.id == id && x.enabled);
        if !ns.iter().any(serving) {
            return Err("these servers serve no user (VPN off): choose a VPN server, or leave the list empty for all".into());
        }
        ns.retain(serving);
    }
    Ok((ps.join(","), ns.join(",")))
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

/// Days and GB typed in are kept to sane sizes (100 years, 1 PB), so `days * 86400` never overflows
const MAX_DAYS: f64 = 36500.0;
const MAX_GB: f64 = 1_000_000.0;

fn days_of(d: f64) -> i64 {
    d.clamp(-MAX_DAYS, MAX_DAYS) as i64
}

fn gb_of(g: f64) -> f64 {
    if g.is_nan() {
        0.0
    } else {
        g.clamp(-MAX_GB, MAX_GB)
    }
}

async fn users_create(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "users:write");
    let count = num(&b["count"]).unwrap_or(1.0).clamp(1.0, 200.0) as i64;
    let base = b["username"].as_str().unwrap_or("").trim().to_string();
    if !base.is_empty() && !valid_cfg_name(&base) {
        return err(StatusCode::BAD_REQUEST, NAME_ERR);
    }
    let gb = gb_of(
        num(&b["traffic_limit_gb"])
            .or_else(|| num(&b["traffic_limit"]))
            .unwrap_or(0.0),
    )
    .max(0.0);
    let days = days_of(num(&b["days"]).unwrap_or(30.0));
    // 0 = no end date; a negative number would have been read as «no end» too
    if days < 0 {
        return err(
            StatusCode::BAD_REQUEST,
            "the days must be 0 (no end) or more",
        );
    }
    let conns = num(&b["max_connections"]).unwrap_or(1.0).max(0.0) as i64;
    // the panel's default list is not the admin's typing: a name it no longer knows is left out, not refused
    let tier = match tier_field(&b) {
        Ok(t) => t,
        Err(r) => return r,
    };
    // 3.70: the tier decides the protocols. No tier and no protocols: the «New user» default tier (setting
    // `default_tier`) with exactly its protocols, never every core; protocols without a tier: the tier they make.
    let typed_protos = list_or(&b["protocols"], "");
    let nodes = list_or(&b["nodes"], "");
    let (typed_protos, nodes) = match checked_lists(&app, &typed_protos, &nodes) {
        Ok(x) => x,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    let tier = match tier {
        Some(t) => t,
        None if !typed_protos.is_empty() => crate::db::tier_of_protocols(&typed_protos),
        None => crate::access::Tier::parse(&app.db.get("default_tier"))
            .unwrap_or(crate::access::Tier::Vip),
    };
    let protos = if typed_protos.is_empty() {
        app.db.service_protocols(tier.service())
    } else {
        typed_protos
    };
    let outside = tier.strict_outside(&protos);
    if !outside.is_empty() {
        return err(
            StatusCode::BAD_REQUEST,
            &format!("outside the {} tier: {}", tier.as_str(), outside.join(", ")),
        );
    }
    let tier = Some(tier);
    let notes = b["notes"].as_str().unwrap_or("");
    let tg = b["tg_id"].as_i64().unwrap_or(0);
    // a date typed in: kept to the same range as when a user is edited
    let expires_ts = b["expires_ts"]
        .as_i64()
        .map(|t| t.clamp(0, now() + days_of(MAX_DAYS) * 86400));
    let name_of = |i: i64| -> String {
        if base.is_empty() {
            "auto".to_string() // USER<n>, lowest free number
        } else if count > 1 {
            // base1, base2 … (still letters and digits only, at most 12 characters)
            let suf = (i + 1).to_string();
            format!(
                "{}{}",
                base.chars().take(12 - suf.len()).collect::<String>(),
                suf
            )
        } else {
            base.clone()
        }
    };
    // every name is checked first: a name taken half way made some users and still said «error»
    if !base.is_empty() && (0..count).any(|i| app.db.name_taken(&name_of(i), 0)) {
        return err(
            StatusCode::BAD_REQUEST,
            "this name is already used by another user",
        );
    }
    // 3.85: every account of the batch, its end date, tier and switch in ONE transaction: all are made or none
    let disabled = b["enabled"].as_bool() == Some(false);
    let made = app.db.create_users(|c| {
        let mut ids = vec![];
        for i in 0..count {
            let u = crate::db::txn::create_user(
                c,
                &name_of(i),
                gb,
                days,
                conns,
                &protos,
                &nodes,
                notes,
                tg,
            )?;
            let e = |x: rusqlite::Error| format!("user {}: {}", u.username, x);
            if let Some(ts) = expires_ts {
                c.execute(
                    "UPDATE users SET expires_at=?1 WHERE id=?2",
                    rusqlite::params![ts, u.id],
                )
                .map_err(e)?;
            }
            if let Some(t) = tier {
                c.execute(
                    "UPDATE users SET tier=?1 WHERE id=?2",
                    rusqlite::params![t.as_str(), u.id],
                )
                .map_err(e)?;
            }
            // 3.78: the form's Active / Disabled switch (made disabled = it waits for the admin)
            if disabled {
                c.execute("UPDATE users SET enabled=0 WHERE id=?1", [u.id])
                    .map_err(e)?;
            }
            ids.push(u.id);
        }
        Ok(ids)
    });
    let ids = match made {
        Ok(ids) => ids,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    let out: Vec<Value> = ids
        .iter()
        .filter_map(|id| app.db.user(*id))
        .map(|u| user_json(&app, &u))
        .collect();
    spawn_sync(&app);
    Json(json!(out)).into_response()
}

/// The optional `tier` of a user body: None when it is not sent, 400 when it is not a known tier
fn tier_field(b: &Value) -> Result<Option<crate::access::Tier>, Response> {
    match &b["tier"] {
        Value::Null => Ok(None),
        Value::String(s) if s.trim().is_empty() => Ok(None),
        Value::String(s) => crate::access::Tier::parse(s)
            .map(Some)
            .ok_or_else(|| err(StatusCode::BAD_REQUEST, "tier: basic, pro or vip")),
        _ => Err(err(StatusCode::BAD_REQUEST, "tier: basic, pro or vip")),
    }
}

async fn users_update(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<i64>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "users:write");
    let Some(u) = app.db.user(id) else {
        return err(StatusCode::NOT_FOUND, "not found");
    };
    let gb = gb_of(num(&b["traffic_limit_gb"]).unwrap_or(u.limit_gb)).max(0.0);
    let exp = match b["expires_ts"].as_i64() {
        Some(t) => t.clamp(0, now() + days_of(MAX_DAYS) * 86400),
        // 0 = no end date; a negative number is a mistake, not «unlimited»
        None => match num(&b["days"]) {
            Some(d) if d > 0.0 => now() + days_of(d) * 86400,
            Some(0.0) => 0,
            Some(_) => {
                return err(
                    StatusCode::BAD_REQUEST,
                    "the days must be 0 (no end) or more",
                )
            }
            None => u.expires_at,
        },
    };
    let conns = num(&b["max_connections"])
        .map(|x| x as i64)
        .unwrap_or(u.max_conn)
        .max(0);
    let protos = if b["protocols"].is_null() {
        u.protocols.clone()
    } else {
        list_or(&b["protocols"], "")
    };
    let nodes = if b["nodes"].is_null() {
        u.nodes.clone()
    } else {
        list_or(&b["nodes"], "")
    };
    // only what was typed now is checked (an old name already saved does not block other changes)
    let typed = (
        if b["protocols"].is_null() {
            ""
        } else {
            protos.as_str()
        },
        if b["nodes"].is_null() {
            ""
        } else {
            nodes.as_str()
        },
    );
    let (protos, nodes) = match checked_lists(&app, typed.0, typed.1) {
        Ok((p, n)) => (
            if b["protocols"].is_null() {
                protos.clone()
            } else {
                p
            },
            if b["nodes"].is_null() {
                nodes.clone()
            } else {
                n
            },
        ),
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    let tier = match tier_field(&b) {
        Ok(t) => t.unwrap_or_else(|| u.tier()),
        Err(r) => return r,
    };
    // 3.70: an account has only its tier's protocols. A new tier without a list gets that tier's protocols.
    let protos = if b["protocols"].is_null() && tier != u.tier() {
        app.db.service_protocols(tier.service())
    } else {
        protos
    };
    // 3.82: a strict account (or one moved to another tier, which is a new delivery) has only its strict tier's
    // protocols; an account from before keeps its tier's wider list while it stays in that tier
    let strict = (u.strict && !u.combo_trial()) || tier != u.tier();
    let outside = if strict {
        tier.strict_outside(&protos)
    } else {
        tier.outside(&protos)
    };
    if !outside.is_empty() {
        return err(
            StatusCode::BAD_REQUEST,
            &format!("outside the {} tier: {}", tier.as_str(), outside.join(", ")),
        );
    }
    let notes = b["notes"].as_str().unwrap_or(&u.notes).to_string();
    let enabled = b["enabled"].as_bool().unwrap_or(u.enabled) as i64;
    let mut username = u.username.clone();
    if let Some(n) = b["username"]
        .as_str()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && *s != u.username)
    {
        if !valid_cfg_name(n) {
            return err(StatusCode::BAD_REQUEST, NAME_ERR);
        }
        if app.db.name_taken(n, id) {
            return err(
                StatusCode::BAD_REQUEST,
                "this name is already used by another user",
            );
        }
        username = n.to_string();
    }
    // a trial that gets more time or data from the admin is not a trial any more (it must not be deleted when it ends)
    let changed_credit = exp != u.expires_at || (gb - u.limit_gb).abs() > f64::EPSILON;
    // quick add (days / GB) on top of the saved values
    let add_days = days_of(num(&b["add_days"]).unwrap_or(0.0));
    let add_gb = gb_of(num(&b["add_gb"]).unwrap_or(0.0));
    // 3.85: the edit, the quick add and the trial's promotion in ONE transaction (the strict flag as decided above)
    let r = app.db.immediate(|c| {
        c.execute(
            "UPDATE users SET username=?1, limit_gb=?2, expires_at=?3, max_conn=?4, protocols=?5, nodes=?6, notes=?7, enabled=?8, warned=0, tier=?10, strict=?11 WHERE id=?9",
            rusqlite::params![username, gb, exp, conns, protos, nodes, notes, enabled, id, tier.as_str(), strict as i64],
        ).map_err(|e| e.to_string())?;
        if add_days > 0 || add_gb > 0.0 {
            crate::db::txn::extend(c, id, add_days, add_gb)?;
        }
        if add_days > 0 || add_gb > 0.0 || changed_credit {
            crate::db::txn::promote_trial(c, id)?;
        }
        Ok(())
    });
    if let Err(e) = r {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    spawn_sync(&app);
    Json(user_json(&app, &app.db.user(id).unwrap_or(u))).into_response()
}

/// Removes a user everywhere: the database rows and the Xray inbounds limited to it (its number is
/// given to the next new user)
pub fn delete_user(app: &App, id: i64) -> Result<(), String> {
    app.db.delete_user(id)?;
    crate::xray::panel::forget_user(app, id);
    Ok(())
}

async fn users_delete(State(app): St, h: HeaderMap, Path(id): Path<i64>) -> Response {
    guard!(app, h, "users:write");
    if let Err(e) = delete_user(&app, id) {
        return err(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("the user was not removed: {}", e),
        );
    }
    spawn_sync(&app);
    Json(json!({ "ok": true })).into_response()
}

/// What a user action may be (the bulk route checks it before it changes anyone)
pub const USER_ACTIONS: [&str; 10] = [
    "extend",
    "reset",
    "reset-traffic",
    "toggle",
    "freeze",
    "enable",
    "disable",
    "regen",
    "delete",
    "upgrade",
];

/// Whether `action` with its body can run at all, before any user is touched
pub fn check_user_action(action: &str, b: &Value) -> Result<(), String> {
    if !USER_ACTIONS.contains(&action) {
        return Err("unknown action".into());
    }
    if action == "upgrade"
        && !b["tier"].is_null()
        && b["tier"]
            .as_str()
            .and_then(crate::access::Tier::parse)
            .is_none()
    {
        return Err("unknown tier".into());
    }
    Ok(())
}

pub fn user_action(app: &App, id: i64, action: &str, b: &Value) -> Result<(), String> {
    check_user_action(action, b)?;
    match action {
        "extend" => app
            .db
            .extend(
                id,
                days_of(num(&b["days"]).unwrap_or(0.0)),
                gb_of(num(&b["gb"]).unwrap_or(0.0)),
            )
            .map(|_| app.db.promote_trial(id)),
        "reset" | "reset-traffic" => app
            .db
            .exec(
                "UPDATE users SET used_bytes=0, warned=0 WHERE id=?1",
                &[&id],
            )
            .map(|_| ()),
        "toggle" | "freeze" => app
            .db
            .exec("UPDATE users SET enabled=1-enabled WHERE id=?1", &[&id])
            .map(|_| ()),
        "enable" => app
            .db
            .exec("UPDATE users SET enabled=1 WHERE id=?1", &[&id])
            .map(|_| ()),
        "disable" => app
            .db
            .exec("UPDATE users SET enabled=0 WHERE id=?1", &[&id])
            .map(|_| ()),
        // 3.69: a new code of 39 digits, keyed credentials from now on (`creds`), new keys and device list, in one
        // transaction
        "regen" => app.db.immediate(|c| crate::db::txn::regen(c, id)),
        "delete" => delete_user(app, id),
        // 3.70: v2ray / gaming -> vip on the same account (same id, code, volume and end date)
        "upgrade" => {
            let to = b["tier"]
                .as_str()
                .and_then(crate::access::Tier::parse)
                .unwrap_or(crate::access::Tier::Vip);
            let add = app.db.service_protocols(to.service());
            app.db
                .immediate(|c| crate::db::txn::upgrade_tier(c, id, to, &add))
                .map(|_| ())
        }
        _ => Err("unknown action".into()),
    }
}

async fn users_action(
    State(app): St,
    h: HeaderMap,
    Path((id, action)): Path<(i64, String)>,
    body: Option<Json<Value>>,
) -> Response {
    guard!(app, h, "users:write");
    let b = body.map(|j| j.0).unwrap_or(Value::Null);
    if let Err(e) = user_action(&app, id, &action, &b) {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    spawn_sync(&app);
    match app.db.user(id) {
        Some(u) => Json(user_json(&app, &u)).into_response(),
        None => Json(json!({"ok": true})).into_response(),
    }
}

// ============================================================ nodes

pub fn node_info(n: &Node) -> Value {
    // 3.85.2: an info stored before it was cleaned on arrival is cleaned here too (`sync::clean_info`)
    serde_json::from_str(&n.info)
        .map(|v| sync::clean_info(v, 0))
        .unwrap_or(json!({}))
}

pub(crate) fn node_json(app: &App, n: &Node, users: &[User]) -> Value {
    let info_pub = node_info(n);
    // 3.71: the same count as the cores' cards: users that this server really serves (its role, a drained server's
    // kept users) with a core of this server, and per core
    let keep = app.db.drain_keep(n);
    let served: Vec<&User> = users
        .iter()
        .filter(|u| app.db.serves(u, n, keep.as_ref()))
        .collect();
    let by: HashMap<&str, usize> = crate::servers::PROTOS
        .iter()
        .map(|p| (*p, served.iter().filter(|u| u.has_proto(p)).count()))
        .collect();
    let assigned = served
        .iter()
        .filter(|u| crate::servers::PROTOS.iter().any(|p| u.has_proto(p)))
        .count();
    json!({
        "id": n.id, "name": n.name, "address": n.address, "endpoint": n.endpoint, "endpoint_mode": n.endpoint_mode,
        "effective_endpoint": endpoint(app, n), "enabled": n.enabled, "online": n.online, "last_sync": n.last_sync,
        "note": n.note, "insecure": n.insecure, "drain": n.drain, "maint": n.maint, "accept_all": n.accept_all,
        "sync_state": n.sync_state, "users": assigned, "users_by": by, "info": info_pub, "role": n.role().as_str(),
        "allowed_tiers": n.tiers().iter().map(|t| t.as_str()).collect::<Vec<_>>(),
        "plain_http": n.id != "local" && n.address.starts_with("http://"),
        // the country of the server's IP (its flag in the panel); empty while unknown
        "cc": crate::exitgeo::cc(app, &n.id),
    })
}

async fn nodes_list(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    let users = app.db.users();
    let v: Vec<Value> = app
        .db
        .nodes()
        .iter()
        .map(|n| node_json(&app, n, &users))
        .collect();
    Json(json!(v)).into_response()
}

/// Servers of this panel may be in one private network (set by the installer or by hand in kanki.env)
fn private_nodes_ok(app: &App) -> bool {
    app.env
        .get("ALLOW_PRIVATE_NODES")
        .map(|v| v.trim() == "1")
        .unwrap_or(false)
}

async fn nodes_add(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "nodes");
    let name = b["name"].as_str().unwrap_or("").trim().to_string();
    let addr = b["address"]
        .as_str()
        .unwrap_or("")
        .trim()
        .trim_end_matches('/')
        .to_string();
    let endpoint = b["endpoint"].as_str().unwrap_or("").trim().to_string();
    let token = b["token"].as_str().unwrap_or("").trim().to_string();
    let insecure = b["insecure"].as_bool().unwrap_or(false);
    if name.is_empty() || addr.is_empty() || token.is_empty() {
        return err(
            StatusCode::BAD_REQUEST,
            "name, API address and token are required",
        );
    }
    if !addr.starts_with("http://") && !addr.starts_with("https://") {
        return err(
            StatusCode::BAD_REQUEST,
            "API address must start with https:// (or http:// for old nodes)",
        );
    }
    // 3.68 SSRF guard: never this server's own loopback or metadata; private networks only when the install says
    // its servers share one (ALLOW_PRIVATE_NODES=1 in kanki.env)
    if let Err(e) = crate::util::public_url(&addr, private_nodes_ok(&app)).await {
        return err(StatusCode::BAD_REQUEST, &format!("API address: {}", e));
    }
    let info = match sync::remote_info_res(&app, &addr, &token, insecure).await {
        Ok(i) => i,
        Err(e) if e.contains(crate::pin::MISMATCH) => return err(StatusCode::BAD_GATEWAY, &e),
        Err(_) => {
            return err(
                StatusCode::BAD_GATEWAY,
                "cannot reach the node (check address / token / firewall / certificate)",
            )
        }
    };
    let id = format!("node-{}", rand_token(10).to_lowercase());
    let mode = if endpoint.is_empty() {
        "panel"
    } else {
        "custom"
    };
    let r = app.db.exec(
        "INSERT INTO nodes(id,name,address,endpoint,token,info,online,insecure,endpoint_mode,note) VALUES(?1,?2,?3,?4,?5,?6,1,?7,?8,?9)",
        &[&id, &name, &addr, &endpoint, &crate::secrets::seal(crate::secrets::NODE_TOKEN, &token), &info.to_string(), &(insecure as i64), &mode, &b["note"].as_str().unwrap_or("")],
    );
    if let Err(e) = r {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    if insecure {
        // the certificate seen just now is the one later syncs expect
        app.adopt_node_pin(&addr, &id);
    }
    // like a server that joins: it never shares a VPN port with another one (a tunnel entry could not carry both)
    let a = app.clone();
    let nid = id.clone();
    tokio::spawn(async move {
        let fixed = crate::servers::fix_ports_of(&a, Some(&nid)).await;
        for m in fixed["moved"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["ok"].as_bool() != Some(true))
        {
            eprintln!("nodes: a port of {} was not moved: {}", nid, m);
        }
        spawn_sync(&a);
    });
    Json(json!({ "ok": true, "id": id })).into_response()
}

async fn nodes_edit(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    let Some(n) = app.db.node(&id) else {
        return err(StatusCode::NOT_FOUND, "not found");
    };
    let name = b["name"]
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(n.name.clone());
    let note = b["note"].as_str().unwrap_or(&n.note).to_string();
    let accept = b["accept_all"].as_bool().unwrap_or(n.accept_all) as i64;
    let mode = match b["endpoint_mode"].as_str() {
        Some("panel") => "panel",
        Some("custom") => "custom",
        _ => n.endpoint_mode.as_str(),
    }
    .to_string();
    let ep = b["endpoint"]
        .as_str()
        .map(|s| s.trim().to_string())
        .unwrap_or(n.endpoint.clone());
    let new_addr = b["address"]
        .as_str()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty());
    let new_token = b["token"]
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let new_insecure = b["insecure"].as_bool();
    // the panel server reaches itself through its own loopback: its address, token and certificate are not set here
    if id == "local"
        && (new_addr.as_ref().is_some_and(|a| *a != n.address)
            || new_token.as_ref().is_some_and(|t| *t != n.token)
            || new_insecure.is_some_and(|i| i != n.insecure))
    {
        return err(
            StatusCode::BAD_REQUEST,
            "the address, token and certificate of the main server cannot be changed",
        );
    }
    if let Some(a) = new_addr.as_deref().filter(|a| *a != n.address) {
        if !a.starts_with("http://") && !a.starts_with("https://") {
            return err(
                StatusCode::BAD_REQUEST,
                "API address must start with https:// (or http:// for old nodes)",
            );
        }
        // the same SSRF guard as a new node: never this server's own loopback or metadata
        if let Err(e) = crate::util::public_url(a, private_nodes_ok(&app)).await {
            return err(StatusCode::BAD_REQUEST, &format!("API address: {}", e));
        }
    }
    let addr = new_addr.unwrap_or(n.address.clone());
    let token = new_token.unwrap_or(n.token.clone());
    let insecure = new_insecure.unwrap_or(n.insecure) as i64;
    // another address, token or certificate setting is saved only once the server answers with it (its token,
    // under a one-off pin like a join): before, a new domain without DNS, or one its certificate does not name,
    // was saved at once and the panel lost the server until it was set back by hand
    let moved = addr != n.address || token != n.token || (insecure != 0) != n.insecure;
    let probe = ProbePin {
        app: app.clone(),
        key: format!("edit-{}", rand_token(10).to_lowercase()),
    };
    if moved {
        if let Err(e) = sync::probe_info(&app, &probe.key, &addr, &token, insecure != 0).await {
            eprintln!("nodes: {} not moved to {}: {}", n.name, addr, e);
            return err(
                StatusCode::BAD_GATEWAY,
                &format!("the server does not answer at {} with these settings, so nothing was changed (its domain must point to it and its certificate must name it): {}", addr, e),
            );
        }
    }
    let r = app.db.exec(
        "UPDATE nodes SET name=?1, note=?2, accept_all=?3, endpoint_mode=?4, endpoint=?5, address=?6, token=?7, insecure=?8 WHERE id=?9",
        &[&name, &note, &accept, &mode, &ep, &addr, &crate::secrets::seal(crate::secrets::NODE_TOKEN, &token), &insecure, &id],
    );
    if let Err(e) = r {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    // the pin it answered with replaces its old ones
    if moved {
        app.take_probe_pin(&probe.key, &id, &n.address, &addr);
    }
    spawn_sync(&app);
    Json(json!({"ok": true})).into_response()
}

async fn nodes_delete(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    if id == "local" {
        return err(StatusCode::BAD_REQUEST, "the main server cannot be deleted");
    }
    if app.db.node(&id).is_none() {
        return err(StatusCode::NOT_FOUND, "not found");
    }
    let n = delete_node(&app, &id);
    let name = n.as_ref().map(|n| n.name.clone()).unwrap_or_default();
    let steps = n
        .iter()
        .map(|n| crate::agents::node_step(&n.id, &n.name))
        .collect();
    let rid = crate::agents::track("node", &name, steps);
    if let Some(n) = n {
        spawn_node_removal(&app, n);
    }
    Json(json!({ "ok": true, "removal": rid })).into_response()
}

/// A node that was deleted while it did not answer: it is asked again until it removes itself
#[derive(Serialize, Deserialize, Clone)]
struct Leftover {
    id: String,
    name: String,
    address: String,
    token: String,
    insecure: bool,
    at: i64,
}

/// Held around every read-change-write of `nodes_leftover` (a node deleted while the loop saves is not lost)
static LEFTOVER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn leftovers(app: &App) -> Vec<Leftover> {
    serde_json::from_str(&app.db.get("nodes_leftover")).unwrap_or_default()
}

fn save_leftovers(app: &App, v: &[Leftover]) {
    app.db.set(
        "nodes_leftover",
        &serde_json::to_string(v).unwrap_or_else(|_| "[]".into()),
    );
}

/// Asks the node to cut its users off, remove its VPN services, close their ports and
/// uninstall its agent (3.6.8+). True when the node confirmed it.
/// 3.77.1: quiet (a deleted server that is gone must not write an error into the log every time it is asked)
async fn remove_remote(app: &Arc<App>, n: &Node) -> bool {
    let empty = SyncReq {
        kcore: Some(json!({})),
        ..Default::default()
    };
    if sync::remote_call_quiet(app, n, "/agent/sync", Some(&json!(empty)))
        .await
        .is_err()
    {
        return false;
    }
    matches!(sync::remote_call_quiet(app, n, "/agent/remove", None).await, Ok(v) if v["ok"].as_bool() == Some(true))
}

/// Removes a deleted node from its server in the background; when it does not answer it is kept
/// and asked again (see `leftover_loop`)
pub(crate) fn spawn_node_removal(app: &Arc<App>, n: Node) {
    let app = app.clone();
    tokio::spawn(async move {
        if remove_remote(&app, &n).await {
            app.forget_node_pins(&n.id, &n.address);
            crate::agents::note_node(&n.id, "done");
            return;
        }
        crate::agents::note_node(&n.id, "off");
        eprintln!("server {} was deleted but did not answer; it is asked to clean itself for {} minutes, then forgotten", n.name, LEFTOVER_TTL / 60);
        let _g = LEFTOVER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut l = leftovers(&app);
        l.retain(|x| x.id != n.id);
        l.push(Leftover {
            id: n.id.clone(),
            name: n.name.clone(),
            address: n.address.clone(),
            token: n.token.clone(),
            insecure: n.insecure,
            at: now(),
        });
        save_leftovers(&app, &l);
    });
}

/// Whether a deleted node that never answered is past the time it is asked again
fn leftover_expired(x: &Leftover, t: i64) -> bool {
    t - x.at > LEFTOVER_TTL
}

/// How long a deleted node that does not answer is asked again: 3.77.1 15 minutes (3.68 had 72 hours; a deleted server
/// has nothing to do with the panel any more, and one that is gone was asked and logged every 30 minutes for days)
const LEFTOVER_TTL: i64 = 15 * 60;

/// The deleted nodes that did not answer are asked again, quietly, to remove themselves: every minute until
/// `LEFTOVER_TTL`, then forgotten; one whose address belongs to a node added again is left alone
pub async fn leftover_loop(app: Arc<App>) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        if !crate::migrate::frozen() {
            leftover_round(&app).await;
        }
    }
}

/// One round of `leftover_loop`
async fn leftover_round(app: &Arc<App>) {
    let list = leftovers(app);
    if list.is_empty() {
        return;
    }
    let used: Vec<String> = app.db.nodes().into_iter().map(|n| n.address).collect();
    let tried: Vec<String> = list.iter().map(|x| x.id.clone()).collect();
    let mut keep = vec![];
    for x in list {
        // 3.85: given up on, its certificate pins and signing state go too (they stayed for good before); the pins
        // of an address a node added again uses are that node's now, only the old id's go
        if used.contains(&x.address) {
            app.forget_node_pins(&x.id, &x.id);
            continue;
        }
        if leftover_expired(&x, now()) {
            app.forget_node_pins(&x.id, &x.address);
            continue;
        }
        let n = Node {
            id: x.id.clone(),
            name: x.name.clone(),
            address: x.address.clone(),
            token: x.token.clone(),
            insecure: x.insecure,
            ..Default::default()
        };
        if remove_remote(app, &n).await {
            app.forget_node_pins(&n.id, &n.address);
            crate::agents::note_node(&n.id, "done");
        } else {
            keep.push(x);
        }
    }
    // a node deleted while this ran is not lost
    let _g = LEFTOVER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut now_list = leftovers(app);
    now_list.retain(|x| keep.iter().any(|k| k.id == x.id) || !tried.contains(&x.id));
    save_leftovers(app, &now_list);
}

/// Removes a VPN node from the panel right away (its users, direct name …) and
/// gives it back, so its server can be told to remove itself (`spawn_node_removal`).
pub(crate) fn delete_node(app: &Arc<App>, id: &str) -> Option<Node> {
    let n = app.db.node(id);
    if let Err(e) = app.db.delete_node(id) {
        eprintln!("{}: not removed from the database: {}", id, e);
        return None;
    }
    // nothing of it stays in the panel: users' server lists, its direct name,
    // where its traffic left to
    for u in app
        .db
        .users()
        .into_iter()
        .filter(|u| u.nodes.split(',').any(|x| x.trim() == id))
    {
        let left: Vec<&str> = u
            .nodes
            .split(',')
            .map(|x| x.trim())
            .filter(|x| !x.is_empty() && *x != id)
            .collect();
        // a user who had only this server moves to the panel server (an empty list would mean "every server")
        let list = if left.is_empty() {
            "local".to_string()
        } else {
            left.join(",")
        };
        if let Err(e) = app
            .db
            .exec("UPDATE users SET nodes=?1 WHERE id=?2", &[&list, &u.id])
        {
            eprintln!(
                "{}: the server list of user {} still names it: {}",
                id, u.id, e
            );
        }
    }
    crate::twin::forget(app, &format!("node:{}", id));
    crate::cores::forget(app, id);
    crate::direct::forget(app, id);
    crate::exitgeo::forget(app, &[id.to_string()]);
    crate::live::forget(id);
    crate::servers::node_gone(app, id);
    n
}

/// Puts server `id` on every account (`add`) or takes it off every one, in one transaction. Accounts without a
/// list follow the server's `accept_all`; an account whose own list would be left empty moves to the panel
/// server (an empty list means "every server", the opposite of what was asked).
fn assign_everyone(app: &App, id: &str, add: bool) -> Result<(), String> {
    app.db.immediate(|c| {
        c.execute(
            "UPDATE nodes SET accept_all=?1 WHERE id=?2",
            rusqlite::params![add as i64, id],
        )
        .map_err(|e| e.to_string())?;
        let lists: Vec<(i64, String)> = {
            let mut q = c
                .prepare("SELECT id, nodes FROM users WHERE TRIM(nodes)<>''")
                .map_err(|e| e.to_string())?;
            let rows = q
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| e.to_string())?;
            rows.collect::<rusqlite::Result<_>>()
                .map_err(|e| e.to_string())?
        };
        for (uid, nodes) in lists {
            let mut list: Vec<&str> = nodes
                .split(',')
                .map(|x| x.trim())
                .filter(|x| !x.is_empty())
                .collect();
            let has = list.contains(&id);
            if add == has {
                continue;
            }
            if add {
                list.push(id);
            } else {
                list.retain(|x| *x != id);
            }
            let joined = if list.is_empty() {
                "local".to_string()
            } else {
                list.join(",")
            };
            c.execute(
                "UPDATE users SET nodes=?1 WHERE id=?2",
                rusqlite::params![joined, uid],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    })
}

async fn nodes_action(
    State(app): St,
    h: HeaderMap,
    Path((id, action)): Path<(String, String)>,
) -> Response {
    guard!(app, h, "nodes");
    let Some(n) = app.db.node(&id) else {
        return err(StatusCode::NOT_FOUND, "not found");
    };
    match action.as_str() {
        "toggle" | "maint" | "maintenance" => {
            let sql = if action == "toggle" {
                "UPDATE nodes SET enabled=1-enabled WHERE id=?1"
            } else {
                "UPDATE nodes SET maint=1-maint WHERE id=?1"
            };
            if let Err(e) = app.db.exec(sql, &[&id]) {
                return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
            }
            spawn_sync(&app);
        }
        "drain" => {
            if let Err(e) = app
                .db
                .exec("UPDATE nodes SET drain=1-drain WHERE id=?1", &[&id])
            {
                return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
            }
            if let Some(n) = app.db.node(&id) {
                app.db.drain_changed(&n);
            }
            spawn_sync(&app);
        }
        "sync" => {
            sync::sync_all(&app).await;
        }
        "assign-all" | "unassign-all" => {
            let add = action == "assign-all";
            if !add && id == "local" {
                return err(
                    StatusCode::BAD_REQUEST,
                    "the main server cannot be removed from all users",
                );
            }
            if let Err(e) = assign_everyone(&app, &id, add) {
                return err(StatusCode::INTERNAL_SERVER_ERROR, &e);
            }
            spawn_sync(&app);
        }
        "health" => {
            let t0 = std::time::Instant::now();
            let info = if n.id == "local" {
                Ok(sync::local_info_async(&app).await)
            } else {
                sync::remote_info_res(&app, &n.address, &n.token, n.insecure).await
            };
            let ms = t0.elapsed().as_millis() as i64;
            return match info {
                Ok(i) => Json(json!({"ok": true, "ms": ms, "services": i["services"], "version": i["version"], "load": i["load"]})).into_response(),
                Err(e) => Json(json!({"ok": false, "ms": ms, "error": e})).into_response(),
            };
        }
        "repair" => {
            let r = if n.id == "local" {
                tokio::task::spawn_blocking(crate::admin::repair_services)
                    .await
                    .ok()
            } else {
                sync::remote_post(&app, &n, "/agent/repair").await
            };
            spawn_sync(&app);
            return Json(json!({"ok": r.is_some(), "result": r})).into_response();
        }
        "update" => {
            if n.id == "local" {
                return err(
                    StatusCode::BAD_REQUEST,
                    "use the panel update button for the main server",
                );
            }
            let r = sync::remote_post(&app, &n, "/agent/update").await;
            let ok = r
                .as_ref()
                .map(|v| v["ok"].as_bool().unwrap_or(false))
                .unwrap_or(false);
            if ok {
                let want = r
                    .as_ref()
                    .and_then(|v| v["version"].as_str().map(|x| x.to_string()))
                    .unwrap_or_default();
                sync::refresh_after_update(&app, vec![n.clone()], &want);
            }
            return Json(json!({"ok": ok, "result": r})).into_response();
        }
        _ => return err(StatusCode::BAD_REQUEST, "unknown action"),
    }
    Json(json!({"ok": true})).into_response()
}

/// Ticks (or unticks) a protocol that is not tied to a VPN node (Xray) for every user.
/// Their servers take the new user list on their next report, within a few seconds.
async fn proto_all(
    State(app): St,
    h: HeaderMap,
    Path((proto, action)): Path<(String, String)>,
) -> Response {
    guard!(app, h, "users:write");
    if !USER_PROTOS.contains(&proto.as_str()) {
        return err(StatusCode::BAD_REQUEST, "unknown protocol");
    }
    let add = match action.as_str() {
        "assign-all" => true,
        "unassign-all" => false,
        _ => return err(StatusCode::BAD_REQUEST, "unknown action"),
    };
    let changed = match app.db.proto_all(&proto, add) {
        Ok(n) => n,
        Err(e) => {
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("nothing was changed: {}", e),
            )
        }
    };
    spawn_sync(&app);
    Json(json!({ "ok": true, "changed": changed })).into_response()
}

#[cfg(test)]
mod plan_tests {
    #[test]
    fn a_plan_with_an_order_is_hidden_not_deleted() {
        let dir =
            std::env::temp_dir().join(format!("kanki-plans-test-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open(dir.join("kanki.db").to_str().unwrap());
        for (n, a) in [("sold", 1), ("free", 1), ("custom", 2)] {
            db.exec("INSERT INTO plans(name,days,gb,toman,usd,conns,active) VALUES(?1,30,10,100000,0,1,?2)", &[&n, &a]).unwrap();
        }
        db.exec("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created) VALUES(1,1,'new',0,'card','1','wait','','',0)", &[]).unwrap();
        let state = || -> Vec<(String, i64)> {
            db.with(|c| {
                let mut s = c
                    .prepare("SELECT name,active FROM plans ORDER BY id")
                    .unwrap();
                let v = s
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                    .unwrap()
                    .filter_map(|x| x.ok())
                    .collect();
                v
            })
        };
        // an order with no plan (NULL) must not make `NOT IN` match nothing
        db.exec("INSERT INTO orders(tg_id,plan_id,kind,target,method,amount,status,ref,discount,created) VALUES(1,NULL,'new',0,'card','1','wait','','',0)", &[]).unwrap();
        // «replace all plans»: the sold one is hidden (its order still finds it), the free one goes, the custom one stays
        db.immediate(|c| super::remove_plans(c, None)).unwrap();
        assert_eq!(
            state(),
            vec![("sold".to_string(), 0), ("custom".to_string(), 2)]
        );
        db.immediate(|c| super::remove_plans(c, Some(1))).unwrap();
        assert_eq!(state().len(), 2);
        // a custom purchase is never removed here; a plan an app order or handover points at is only retired
        assert_eq!(
            db.immediate(|c| super::remove_plans(c, Some(3))).unwrap(),
            0
        );
        db.exec("INSERT INTO plans(name,days,gb,toman,usd,conns,active) VALUES('app',30,10,1,0,1,1),('intent',30,10,1,0,1,1)", &[]).unwrap();
        db.exec("INSERT INTO app_orders(public_id,plan_id,toman,ton_nano,memo,wallet,created) SELECT 'x',id,1,'1','m','w',0 FROM plans WHERE name='app'", &[]).unwrap();
        db.exec("INSERT INTO app_intents(token,plan_id,created,exp) SELECT 't',id,0,0 FROM plans WHERE name='intent'", &[]).unwrap();
        db.immediate(|c| super::remove_plans(c, None)).unwrap();
        let s = state();
        assert!(
            s.contains(&("app".to_string(), 0)) && s.contains(&("intent".to_string(), 0)),
            "{:?}",
            s
        );
    }

    /// a plan list with one wrong plan adds nothing and keeps the old plans; days may not be negative
    #[tokio::test]
    async fn a_bulk_plan_load_is_all_or_nothing() {
        use axum::http::StatusCode;
        use tower::ServiceExt;
        let app = crate::test_app();
        let t = crate::auth::test_session(&app);
        let count = || {
            app.db.with(|c| {
                c.query_row("SELECT COUNT(*) FROM plans WHERE active=1", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
            })
        };
        let before = count();
        let call = |b: serde_json::Value| {
            let (app, t) = (app.clone(), t.clone());
            async move {
                let r = axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/plans/bulk")
                    .header("content-type", "application/json")
                    .header("x-forwarded-for", "203.0.113.72")
                    .header("authorization", format!("Bearer {}", t))
                    .body(axum::body::Body::from(b.to_string()))
                    .unwrap();
                crate::api::master_router(app)
                    .oneshot(r)
                    .await
                    .unwrap()
                    .status()
            }
        };
        let bad = serde_json::json!({"replace": true, "plans": [{"name": "a", "days": 30, "toman": 1000}, {"name": "b", "days": -5}]});
        assert_eq!(call(bad).await, StatusCode::BAD_REQUEST);
        assert_eq!(count(), before);
        let ok = serde_json::json!({"replace": true, "plans": [{"name": "a", "days": 30, "toman": 1000}, {"name": "b", "days": 0, "gb": 10}]});
        assert_eq!(call(ok).await, StatusCode::OK);
        assert_eq!(count(), 2);
    }
}

#[cfg(test)]
mod token_rights_tests {
    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode};
    use axum::Json;
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::{atomic::AtomicI64, Arc, Mutex};

    fn app() -> Arc<crate::App> {
        let dir = std::env::temp_dir().join(format!("kanki-rights-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open(dir.join("kanki.db").to_str().unwrap());
        Arc::new(crate::App {
            db,
            env: HashMap::new(),
            hy2_allowed: Mutex::new(HashMap::new()),
            limits: Mutex::new(HashMap::new()),
            reported: Mutex::new(HashMap::new()),
            login_fails: Mutex::new(HashMap::new()),
            sync_lock: tokio::sync::Mutex::new(()),
            bot_alive: AtomicI64::new(0),
            http: reqwest::Client::new(),
            http_insecure: reqwest::Client::new(),
            pin_clients: Mutex::new(HashMap::new()),
        })
    }

    fn token_headers(app: &crate::App, scopes: &str) -> HeaderMap {
        let t = "test-token-0123456789";
        app.db.exec("INSERT INTO api_tokens(name,hash,prefix,scopes,created,last_used,expires) VALUES('t',?1,'test',?2,0,0,?3)", &[&crate::util::sha256_hex(t), &scopes, &(crate::util::now() + 3600)]).unwrap();
        let mut h = HeaderMap::new();
        h.insert(
            axum::http::header::AUTHORIZATION,
            format!("Bearer {}", t).parse().unwrap(),
        );
        h
    }

    /// A user is made only with known protocols and servers, a bulk name taken half way makes nobody, a
    /// negative number of days is refused; an old default list with a name no longer known still works
    #[tokio::test]
    async fn new_users_take_only_known_names() {
        let app = app();
        let h = token_headers(&app, "users:write");
        let call = |b: serde_json::Value| {
            let (a, h) = (app.clone(), h.clone());
            async move { super::users_create(State(a), h, Json(b)).await.status() }
        };
        assert_eq!(
            call(json!({"username": "alice1", "protocols": ["wg", "nope"]})).await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            call(json!({"username": "alice2", "nodes": ["ghost"]})).await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            call(json!({"username": "alice3", "days": -3})).await,
            StatusCode::BAD_REQUEST
        );
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode) VALUES('n1','DE','https://a','','t','panel')", &[]).unwrap();
        assert_eq!(
            call(json!({"username": "alice4", "nodes": ["n1"], "protocols": "wg,wg,awg"})).await,
            StatusCode::OK
        );
        assert_eq!(
            app.db
                .users()
                .iter()
                .find(|u| u.username == "alice4")
                .unwrap()
                .protocols,
            "wg,awg"
        );
        assert_eq!(
            call(json!({"username": "bob", "count": 3})).await,
            StatusCode::OK
        );
        // bob1 … bob3 exist: «bob» again stops before making anyone
        let before = app.db.users().len();
        assert_eq!(
            call(json!({"username": "bob", "count": 5})).await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(app.db.users().len(), before);
        // 3.70: the old default list never decides the cores of a new user; the default tier does
        app.db.set("default_protocols", "wg,ovpn,hy2");
        assert_eq!(call(json!({"username": "carol1"})).await, StatusCode::OK);
        assert_eq!(
            app.db
                .users()
                .iter()
                .find(|u| u.username == "carol1")
                .unwrap()
                .protocols,
            "xray,hy2,awg,wg"
        );
        assert!(app
            .db
            .users()
            .iter()
            .all(|u| !u.username.starts_with("alice") || u.username == "alice4"));
        // a server whose VPN serves nobody is left out of a user's list; a list of only such servers is refused
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,enabled) VALUES('r1','IR','https://b','','t','panel',0)", &[]).unwrap();
        assert_eq!(
            call(json!({"username": "dave1", "nodes": ["r1", "n1"]})).await,
            StatusCode::OK
        );
        assert_eq!(
            app.db
                .users()
                .iter()
                .find(|u| u.username == "dave1")
                .unwrap()
                .nodes,
            "n1"
        );
        assert_eq!(
            call(json!({"username": "dave2", "nodes": ["r1"]})).await,
            StatusCode::BAD_REQUEST
        );
    }

    #[tokio::test]
    async fn an_api_token_cannot_change_the_update_source_or_the_bot_admins() {
        let app = app();
        let h = token_headers(&app, "settings");
        // an invalid repo: even if the check were missing nothing would be written to /etc/kanki/repo
        let r = super::settings_put(
            State(app.clone()),
            h.clone(),
            Json(json!({"update_repo": "not a repo"})),
        )
        .await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        let r =
            crate::admin::bot_put_for_test(app.clone(), h.clone(), json!({"admins": "123"})).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        assert_eq!(app.db.get("bot_admins"), "");
        // using a token marks it as used
        app.db
            .exec("UPDATE api_tokens SET last_used=0", &[])
            .unwrap();
        assert!(crate::auth::identify(&app, &h).is_some());
        let used: i64 = app.db.with(|c| {
            c.query_row("SELECT last_used FROM api_tokens", [], |r| r.get(0))
                .unwrap()
        });
        assert!(used > 0);
    }

    #[test]
    fn the_join_token_is_taken_once_and_given_back_on_failure() {
        let app = app();
        app.db.set("join_token", "abc");
        app.db
            .set("join_expires", &(crate::util::now() + 3600).to_string());
        let c = super::JoinClaim::take(&app, "abc").unwrap();
        // a second registration at the same time is refused
        assert!(super::JoinClaim::take(&app, "abc").is_none());
        drop(c);
        // failed (not used): the installer can run the same command again
        let mut c = super::JoinClaim::take(&app, "abc").unwrap();
        c.used = true;
        drop(c);
        assert!(super::JoinClaim::take(&app, "abc").is_none());
        assert_eq!(app.db.get("join_token"), "");
    }
}

#[cfg(test)]
mod node_route_tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    async fn call(
        app: &std::sync::Arc<crate::App>,
        t: &str,
        m: &str,
        uri: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut r = axum::http::Request::builder()
            .method(m)
            .uri(uri)
            .header("content-type", "application/json")
            .header("x-forwarded-for", "203.0.113.72");
        if !t.is_empty() {
            r = r.header("authorization", format!("Bearer {}", t));
        }
        let res = crate::api::master_router(app.clone())
            .oneshot(r.body(axum::body::Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let st = res.status();
        let b = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        (st, serde_json::from_slice(&b).unwrap_or_default())
    }

    /// the panel server keeps its own address, token and certificate; another server's address is checked
    /// like a new one's (no loopback, no metadata, a scheme)
    #[tokio::test]
    async fn a_node_edit_cannot_point_the_panel_at_itself() {
        let app = crate::test_app();
        let t = crate::auth::test_session(&app);
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode) VALUES('n1','DE','https://5.5.5.1:2096','','tok','panel')", &[]).unwrap();
        for bad in [
            "http://127.0.0.1:2096",
            "https://169.254.169.254",
            "ftp://5.5.5.2",
            "5.5.5.2:2096",
        ] {
            let (st, _) = call(&app, &t, "PUT", "/api/nodes/n1", json!({ "address": bad })).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{}", bad);
            assert_eq!(app.db.node("n1").unwrap().address, "https://5.5.5.1:2096");
        }
        if app.db.node("local").is_none() {
            app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode) VALUES('local','Main','http://127.0.0.1:2096','','ltok','panel')", &[]).unwrap();
        }
        let local = app.db.node("local").unwrap();
        for b in [
            json!({ "address": "https://5.5.5.3:2096" }),
            json!({ "token": "other-token" }),
            json!({ "insecure": !local.insecure }),
        ] {
            let (st, _) = call(&app, &t, "PUT", "/api/nodes/local", b.clone()).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{}", b);
        }
        let after = app.db.node("local").unwrap();
        assert_eq!(
            (after.address, after.token, after.insecure),
            (local.address, local.token, local.insecure)
        );
        // its name may change
        let (st, _) = call(
            &app,
            &t,
            "PUT",
            "/api/nodes/local",
            json!({ "name": "Main" }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        // no session: refused
        let (st, _) = call(&app, "", "PUT", "/api/nodes/n1", json!({ "name": "x" })).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        // a server that is not there
        let (st, _) = call(&app, &t, "DELETE", "/api/nodes/n-missing", json!({})).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }

    /// Regression: a new address (a domain without DNS, or one its certificate does not name) was saved at once and
    /// the panel lost the server. Now it is saved only once the server answers there; else nothing changes.
    #[tokio::test]
    async fn a_node_keeps_its_address_when_the_new_one_does_not_answer() {
        let app = crate::test_app_env(&[("ALLOW_PRIVATE_NODES", "1")]);
        let t = crate::auth::test_session(&app);
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode) VALUES('n9','SE','https://5.5.5.1:2096','','tok','panel')", &[]).unwrap();
        // a "server" on this machine's own network address (loopback is refused before any call) that hangs up
        // on every connection, like a certificate for another name: nothing leaves this machine
        let ip = {
            let u = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
            u.connect("10.255.255.255:9").unwrap();
            u.local_addr().unwrap().ip()
        };
        assert!(!ip.is_loopback() && !ip.is_unspecified(), "{}", ip);
        let l = tokio::net::TcpListener::bind((ip, 0)).await.unwrap();
        let new = format!("https://{}", l.local_addr().unwrap());
        let hang_up = tokio::spawn(async move {
            while let Ok((c, _)) = l.accept().await {
                drop(c);
            }
        });
        let before = app.db.node("n9").unwrap();
        for b in [
            json!({ "address": new }),
            json!({ "address": new, "name": "Sweden" }),
        ] {
            let (st, v) = call(&app, &t, "PUT", "/api/nodes/n9", b.clone()).await;
            assert_eq!(st, StatusCode::BAD_GATEWAY, "{} {}", b, v);
        }
        let after = app.db.node("n9").unwrap();
        assert_eq!(
            (after.address, after.token, after.name),
            (before.address, before.token, before.name)
        );
        // a field that does not move it is saved without asking the server
        let (st, _) = call(
            &app,
            &t,
            "PUT",
            "/api/nodes/n9",
            json!({ "name": "Sweden" }),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(app.db.node("n9").unwrap().name, "Sweden");
        hang_up.abort();
    }

    /// one bad field refuses the whole save; DNS servers are IP addresses and links are https:// addresses
    #[tokio::test]
    async fn settings_are_checked_whole_before_any_is_saved() {
        let app = crate::test_app();
        let t = crate::auth::test_session(&app);
        for bad in [
            json!({ "panel_name": "X", "dns": "1.1.1.1, evil.example.com" }),
            json!({ "panel_name": "X", "dns": "1.1.1.1\nPostUp = rm -rf /" }),
            json!({ "panel_name": "X", "sub_base": "http://sub.example.com" }),
            json!({ "panel_name": "X", "zp_callback": "https://a.example.com/\r\nX: y" }),
            json!({ "panel_name": "X", "endpoint": "a.example.com:443" }),
            json!({ "panel_name": "X", "update_repo": "../evil" }),
            json!({ "panel_name": "X", "def_days": "abc" }),
            json!({ "panel_name": "X", "def_gb": "-1" }),
            json!({ "panel_name": "X", "def_conns": "1.5" }),
            json!({ "panel_name": "X", "autodel_hours": "0" }),
            json!({ "panel_name": "X", "mtu_budget": "9000" }),
        ] {
            let (st, _) = call(&app, &t, "PUT", "/api/settings", bad.clone()).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{}", bad);
            assert_ne!(app.db.get("panel_name"), "X", "{}", bad);
        }
        let (st, v) = call(&app, &t, "PUT", "/api/settings", json!({ "panel_name": "X", "dns": "1.1.1.1,2606:4700::1111", "sub_base": "https://sub.example.com/", "def_days": "45", "def_gb": "", "autodel_hours": "48" })).await;
        assert_eq!(st, StatusCode::OK, "{}", v);
        assert_eq!(
            (
                app.db.get("panel_name"),
                app.db.get("dns"),
                app.db.get("sub_base")
            ),
            (
                "X".into(),
                "1.1.1.1, 2606:4700::1111".into(),
                "https://sub.example.com".into()
            )
        );
        assert_eq!(
            (app.db.get("def_days"), app.db.get("autodel_hours")),
            ("45".into(), "48".into())
        );
        assert!(
            !super::valid_repo("a/..")
                && !super::valid_repo("./b")
                && super::valid_repo("kanki/kanki-panel")
        );
    }

    /// an account that is off gets no config and no link; a server that is off or has no Hysteria2 gives 404
    #[tokio::test]
    async fn only_an_active_account_gets_configs_and_links() {
        let app = crate::test_app();
        let info =
            json!({ "hy2_port": "8443", "wg_pub": "c2VydmVy", "wg_port": "51820" }).to_string();
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online) VALUES('n1','DE','https://5.5.5.1:2096','5.5.5.1','tok','custom',?1,1)", &[&info]).unwrap();
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online,enabled) VALUES('n2','FR','https://5.5.5.2:2096','5.5.5.2','tok','custom',?1,1,0)", &[&info]).unwrap();
        let u = app
            .db
            .create_user("act", 0.0, 30, 1, "hy2,wg,awg,xray", "n1,n2", "", 0)
            .unwrap();
        let uri = |node: &str, proto: &str| {
            format!(
                "/api/config/{}/{}?sub={}&node={}",
                u.id,
                proto,
                u.sub_code(),
                node
            )
        };
        let (st, _) = call(&app, "", "GET", &uri("n1", "hysteria2"), json!(null)).await;
        assert_eq!(st, StatusCode::OK);
        assert!(!super::v2_links(&app, &u).is_empty());
        let (st, _) = call(&app, "", "GET", &uri("n2", "hysteria2"), json!(null)).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "a server that is off");
        let (st, _) = call(&app, "", "GET", &uri("n1", "vless"), json!(null)).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        app.db
            .exec("UPDATE users SET enabled=0 WHERE id=?1", &[&u.id])
            .unwrap();
        let off = app.db.user(u.id).unwrap();
        let (st, _) = call(&app, "", "GET", &uri("n1", "hysteria2"), json!(null)).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert!(
            super::v2_links(&app, &off).is_empty() && super::other_app_links(&app, &off).is_empty()
        );
        assert!(super::amnezia_configs(&app, &off).await.is_empty());
        assert_eq!(super::host_port("2001:db8::1", "443"), "[2001:db8::1]:443");
    }

    /// taking a server off everyone never leaves an account with an empty list (= every server)
    #[tokio::test]
    async fn unassigning_a_server_never_opens_every_server() {
        let app = crate::test_app();
        let t = crate::auth::test_session(&app);
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode) VALUES('n1','DE','https://5.5.5.1:2096','','tok','panel')", &[]).unwrap();
        let only = app
            .db
            .create_user("only-n1", 0.0, 30, 1, "wg", "n1", "", 0)
            .unwrap();
        let both = app
            .db
            .create_user("both", 0.0, 30, 1, "wg", "n1,local", "", 0)
            .unwrap();
        let all = app
            .db
            .create_user("all", 0.0, 30, 1, "wg", "", "", 0)
            .unwrap();
        let (st, _) = call(&app, &t, "POST", "/api/nodes/n1/unassign-all", json!({})).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(app.db.user(only.id).unwrap().nodes, "local");
        assert_eq!(app.db.user(both.id).unwrap().nodes, "local");
        assert_eq!(app.db.user(all.id).unwrap().nodes, "");
        assert!(!app.db.node("n1").unwrap().accept_all);
        let (st, _) = call(&app, &t, "POST", "/api/nodes/n1/assign-all", json!({})).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(app.db.user(only.id).unwrap().nodes, "local,n1");
        assert!(app.db.node("n1").unwrap().accept_all);
    }

    /// the panel-wide join token adds a server; it cannot take over one added in Servers, and a refused join
    /// gives the token back
    #[tokio::test]
    async fn the_panel_wide_token_cannot_take_over_a_servers_node() {
        let app = crate::test_app();
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode) VALUES('n-de','DE','https://5.5.5.9:2096','','tok','panel')", &[]).unwrap();
        crate::agents::save_servers(
            &app,
            &[crate::agents::TServer {
                id: "s-de".into(),
                name: "DE".into(),
                node: "n-de".into(),
                ..Default::default()
            }],
        );
        app.db.set("join_token", "panel-wide-join-token-0123456789");
        app.db
            .set("join_expires", &(crate::util::now() + 3600).to_string());
        let (st, _) = call(&app, "", "POST", "/join/register", json!({ "token": "panel-wide-join-token-0123456789", "address": "https://5.5.5.9:2096", "node_token": "new-token" })).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(app.db.node("n-de").unwrap().token, "tok");
        assert_eq!(
            app.db.get("join_token"),
            "panel-wide-join-token-0123456789",
            "given back"
        );
        let (st, _) = call(
            &app,
            "",
            "POST",
            "/join/register",
            json!({ "token": "wrong", "address": "https://5.5.5.9:2096", "node_token": "x" }),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }
}

#[cfg(test)]
mod size_tests {
    #[test]
    fn huge_days_and_gb_are_capped() {
        assert_eq!(super::days_of(1e300), 36500);
        assert_eq!(super::days_of(-1e300), -36500);
        assert_eq!(super::days_of(30.0), 30);
        assert_eq!(super::days_of(f64::NAN), 0);
        assert_eq!(super::gb_of(f64::INFINITY), 1_000_000.0);
        assert_eq!(super::gb_of(f64::NAN), 0.0);
        assert_eq!(super::gb_of(10.5), 10.5);
        // the biggest expiry still fits
        assert!(crate::util::now()
            .checked_add(super::days_of(1e300) * 86400)
            .is_some());
    }
}

#[cfg(test)]
mod proto_all_tests {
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
}

// ============================================================ node join (one-time token)

/// Admin: make a one-time token (3.69: valid for 15 minutes). The new server runs the installer with it and registers itself.
async fn node_join_token(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    let token = rand_token(40);
    // 3.69: 15 minutes, one use
    let exp = now() + crate::servers::JOIN_VALID;
    app.db.set("join_token", &token);
    app.db.set("join_expires", &exp.to_string());
    crate::servers::panel_pin(&app).await;
    Json(json!({ "token": token, "expires": exp, "panel": crate::servers::panel_url(&app), "repo": crate::admin::repo(), "pin": crate::servers::panel_pin_word() })).into_response()
}

/// The join token of a registration, taken (out of the settings, or out of its server) while the registration
/// runs, so two registrations at once cannot both use it. Dropped without `used` (the registration failed), it is
/// put back unless a new token was made meanwhile.
struct JoinClaim {
    app: Arc<App>,
    what: Claimed,
    used: bool,
}

enum Claimed {
    /// the panel-wide token of Add node, and when it runs out
    Panel { token: String, expires: String },
    /// the token of one server added in Servers (its VPN part)
    Server(Box<crate::agents::TServer>),
}

static JOIN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl JoinClaim {
    fn take(app: &Arc<App>, given: &str) -> Option<JoinClaim> {
        let _g = JOIN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = crate::servers::claim_join(app, given) {
            return Some(JoinClaim {
                app: app.clone(),
                what: Claimed::Server(Box::new(s)),
                used: false,
            });
        }
        let want = app.db.get("join_token");
        let exp: i64 = app.db.get("join_expires").parse().unwrap_or(0);
        if want.is_empty() || given.is_empty() || !util::ct_eq(given, &want) || exp < now() {
            return None;
        }
        app.db.set("join_token", "");
        Some(JoinClaim {
            app: app.clone(),
            what: Claimed::Panel {
                token: want,
                expires: exp.to_string(),
            },
            used: false,
        })
    }

    fn server(&self) -> Option<&crate::agents::TServer> {
        match &self.what {
            Claimed::Server(s) => Some(s),
            Claimed::Panel { .. } => None,
        }
    }
}

impl Drop for JoinClaim {
    fn drop(&mut self) {
        if self.used {
            return;
        }
        let _g = JOIN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        match &self.what {
            Claimed::Server(s) => crate::servers::give_join_back(&self.app, s),
            Claimed::Panel { token, expires } => {
                if self.app.db.get("join_token").is_empty()
                    && self.app.db.get("join_expires") == *expires
                {
                    self.app.db.set("join_token", token);
                }
            }
        }
    }
}

/// The pin, client and signing state a join's first contact made under its one-off key: they go on every way out
/// of the join (an error, or the installer hanging up while the panel waits, which drops the request), so no
/// stray pin is left behind. `take_probe_pin` has copied it to the node's keys by then on success.
struct ProbePin {
    app: Arc<App>,
    key: String,
}

impl Drop for ProbePin {
    fn drop(&mut self) {
        self.app.forget_node_pins(&self.key, &self.key);
    }
}

/// Public: called by the installer on the new server once its agent runs. The one-time token is the only credential.
async fn node_join_register(State(app): St, Json(b): Json<Value>) -> Response {
    let given = b["token"].as_str().unwrap_or("").trim().to_string();
    // the token of one server added in Servers (its VPN part), or the panel-wide one of Add node, taken here
    // before any wait, so two registrations at once cannot both use it; it is given back if this one fails (the
    // installer says "run the same command again")
    let Some(mut claim) = JoinClaim::take(&app, &given) else {
        return err(
            StatusCode::FORBIDDEN,
            "the join token is wrong, already used or expired",
        );
    };
    let server = claim.server().cloned();
    let name = server
        .as_ref()
        .map(|s| s.name.clone())
        .unwrap_or_else(|| b["name"].as_str().unwrap_or("").trim().to_string());
    let addr = b["address"]
        .as_str()
        .unwrap_or("")
        .trim()
        .trim_end_matches('/')
        .to_string();
    let endpoint = b["endpoint"].as_str().unwrap_or("").trim().to_string();
    let token = b["node_token"].as_str().unwrap_or("").trim().to_string();
    let insecure = b["insecure"].as_bool().unwrap_or(false);
    if token.is_empty() || !addr.starts_with("https://") {
        return err(
            StatusCode::BAD_REQUEST,
            "address (https://...) and node_token are required",
        );
    }
    // 3.68 SSRF guard: a joining server cannot point the panel at the panel's own loopback or cloud metadata
    if let Err(e) = crate::util::public_url(&addr, private_nodes_ok(&app)).await {
        return err(StatusCode::BAD_REQUEST, &format!("address: {}", e));
    }
    let name = if name.is_empty() {
        format!("node-{}", rand_token(4).to_lowercase())
    } else {
        name
    };
    // the same server registering twice (re-run after a firewall fix, or a reinstall with a new
    // self-signed certificate) updates its row instead of adding a copy, with fresh pins
    // a replaced machine (Servers › ⋯ › Replace the machine) is the server's own node, whatever its new address
    let replacing = server
        .as_ref()
        .filter(|s| s.replace && !s.node.is_empty())
        .and_then(|s| app.db.node(&s.node));
    let existing = match &replacing {
        Some(n) => Some(n.id.clone()),
        None => app
            .db
            .nodes()
            .into_iter()
            .find(|n| n.address == addr)
            .map(|n| n.id),
    };
    // one server's own join token only ever speaks for that server: it cannot take over (and reset the pinned
    // certificate of) another server's node that happens to have this address
    if let (Some(s), Some(id)) = (&server, &existing) {
        if replacing.is_none() && !s.node.is_empty() && &s.node != id {
            return err(
                StatusCode::CONFLICT,
                "this address belongs to another server's node",
            );
        }
        if replacing.is_none()
            && s.node.is_empty()
            && crate::servers::node_owner(&app, id).is_some_and(|o| o != s.id)
        {
            return err(
                StatusCode::CONFLICT,
                "this address belongs to another server's node",
            );
        }
    }
    // the panel-wide token adds a server; it never takes over the panel server or one added in Servers
    if let (None, Some(id)) = (&server, &existing) {
        if id == "local" || crate::servers::node_owner(&app, id).is_some() {
            return err(
                StatusCode::CONFLICT,
                "this address belongs to a server added in Servers: use its own command",
            );
        }
    }
    // asked under a one-off key: the pins of a known node stay until the new one answered with its token
    let probe = ProbePin {
        app: app.clone(),
        key: format!("join-{}", rand_token(10).to_lowercase()),
    };
    let info = match sync::probe_info(&app, &probe.key, &addr, &token, insecure).await {
        Ok(i) => i,
        Err(e) => {
            eprintln!("join: {} did not answer: {}", addr, e);
            return err(StatusCode::BAD_GATEWAY, "the panel cannot reach the node (open the node API port in its firewall, then run the same command again)");
        }
    };
    let mode = if endpoint.is_empty() {
        "panel"
    } else {
        "custom"
    };
    // a server added in Servers says whether its VPN serves users (a relay in Iran: off)
    let enabled = server.as_ref().map(|s| s.vpn).unwrap_or(true) as i64;
    let id = match existing {
        Some(id) => {
            let r = app.db.exec(
                "UPDATE nodes SET token=?1, endpoint=?2, endpoint_mode=?3, insecure=?4, info=?5, online=1, address=?7 WHERE id=?6",
                &[&crate::secrets::seal(crate::secrets::NODE_TOKEN, &token), &endpoint, &mode, &(insecure as i64), &info.to_string(), &id, &addr],
            );
            if let Err(e) = r {
                return err(StatusCode::BAD_REQUEST, &e);
            }
            id
        }
        None => {
            let id = format!("node-{}", rand_token(10).to_lowercase());
            let r = app.db.exec(
                "INSERT INTO nodes(id,name,address,endpoint,token,info,online,insecure,endpoint_mode,note,enabled) VALUES(?1,?2,?3,?4,?5,?6,1,?7,?8,?9,?10)",
                &[&id, &name, &addr, &endpoint, &crate::secrets::seal(crate::secrets::NODE_TOKEN, &token), &info.to_string(), &(insecure as i64), &mode, &"joined with a one-time token", &enabled],
            );
            if let Err(e) = r {
                return err(StatusCode::BAD_REQUEST, &e);
            }
            id
        }
    };
    // its old pins (a reinstall has a new self-signed certificate) give way to the one it answered with
    let old_addr = replacing
        .as_ref()
        .map(|n| n.address.clone())
        .unwrap_or_else(|| addr.clone());
    app.take_probe_pin(&probe.key, &id, &old_addr, &addr);
    // one use only
    claim.used = true;
    if let Some(s) = &server {
        crate::servers::joined(&app, &s.id, &id);
    }
    // a new server never shares a VPN port with another one (a tunnel entry could not carry both)
    let a = app.clone();
    let nid = id.clone();
    tokio::spawn(async move {
        let fixed = crate::servers::fix_ports_of(&a, Some(&nid)).await;
        for m in fixed["moved"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["ok"].as_bool() != Some(true))
        {
            eprintln!("join: a port of {} was not moved: {}", nid, m);
        }
        sync::sync_all(&a).await;
    });
    Json(json!({ "ok": true, "id": id })).into_response()
}

// ============================================================ settings / plans

/// The settings `GET /api/settings` shows masked (3.68)
pub const MASKED_SETTINGS: &[&str] = &["np_key", "zp_merchant", "toncenter_key", "card_number"];
/// What a masked value starts with: one sent back unchanged is not saved over the real value
pub const MASK: &str = "••••";

/// `••••` and the last 4 characters ("" stays "")
pub fn mask_secret(v: &str) -> String {
    if v.is_empty() {
        return String::new();
    }
    let tail: String = v
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if v.chars().count() <= 8 {
        MASK.to_string()
    } else {
        format!("{}{}", MASK, tail)
    }
}

pub const SETTING_KEYS: &[&str] = &[
    "dns",
    "mtu",
    "default_protocols",
    "default_tier",
    "upgrade_credit_pct",
    "sales_on",
    "trial_on",
    "card_on",
    "card_number",
    "card_holder",
    "wallet_on",
    "wallet_text",
    "ton_address",
    "usdt_address",
    "usd_rate",
    "np_on",
    "np_key",
    "np_coins",
    "zp_on",
    "zp_merchant",
    "zp_callback",
    "support",
    "app_link",
    "welcome",
    "ref_gb",
    "ref_days",
    "ref_pct",
    "ref_new_pct",
    "trial_offer_pct",
    "warn_on",
    "backup_on",
    "channel",
    "panel_name",
    "lang",
    "theme",
    "color",
    "refresh",
    "endpoint",
    "sub_base",
    "awg_compat",
    "conn_limit_on",
    "tg_alerts",
    "logo",
    "price_rules",
    // v2.8.4: ready values of the "New user" form
    "def_gb",
    "def_days",
    "def_conns",
    // 3.21: servers offline for too long are removed (cleanup.rs)
    "autodel_on",
    "autodel_hours",
    "autodel_iran",
    // 3.23: custom purchase in the mini app (shop.rs), the chat menu button, button colours of the bot
    "cp_on",
    "cp_min_gb",
    "cp_max_gb",
    "cp_days",
    "cp_users",
    "mini_menu",
    "brand_name",
    "bst_buy",
    "bst_trial",
    "bst_my",
    "bst_renew",
    "bst_guide",
    "bst_ref",
    "bst_app",
    "bst_support",
    "bst_renew_this",
    "bst_pay",
    "bst_disc",
    "bst_shop",
    "bst_miniapp",
    "bst_amz",
    "bst_cfg",
    // 3.29: TON checked on the chain and Telegram Stars, both at today's price (pay.rs)
    "ton_on",
    "stars_on",
    "star_usd",
    "toncenter_key",
    // 3.30: the Windows app in the connection guide
    "win_link",
    // 3.32: automatic MTU (mtu.rs): on/off and the largest packet on the mobile network
    "mtu_auto",
    "mtu_budget",
    // 3.49: the shop's one price list (shop.rs) and what a gaming plan gives
    "pricing",
    "game_protocols",
    // 3.58.1: what a V2Ray account gets, and plain WireGuard through the Iran tunnels on or off
    "v2ray_protocols",
    "wg_tunnel_on",
    // 3.56: the short trial, the offers after it, the win-back and the on-time renewal gift (bot.rs)
    "trial_mb",
    "trial_hours",
    "app_trial_mb",
    "app_trial_hours",
    "app_offer_pct",
    "app_offer_hours",
    "trial_offer_hours",
    "back_pct",
    "back_hours",
    "renew_bonus_pct",
];

/// "owner/repo" with only the characters GitHub allows (never "." or "..": the name goes into a URL path)
fn valid_repo(r: &str) -> bool {
    let mut it = r.split('/');
    let ok = |s: &str| {
        !s.is_empty()
            && !s.contains("..")
            && s != "."
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    };
    matches!((it.next(), it.next(), it.next()), (Some(a), Some(b), None) if ok(a) && ok(b))
}

async fn settings_get(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    let mut m = serde_json::Map::new();
    for k in SETTING_KEYS {
        let v = app.db.get(k);
        // 3.68: payment keys never leave the panel whole: their last 4 characters show that one is set
        m.insert(
            k.to_string(),
            json!(if MASKED_SETTINGS.contains(k) {
                mask_secret(&v)
            } else {
                v
            }),
        );
    }
    // removing servers that stay offline: off unless switched on (3.68), after 24 hours
    let (on, hours, _) = crate::cleanup::auto_settings(&app);
    m.insert("autodel_on".into(), json!(if on { "1" } else { "0" }));
    m.insert("autodel_hours".into(), json!(hours.to_string()));
    m.insert("sub_domain".into(), json!(app.db.get("sub_domain")));
    m.insert(
        "web_bind".into(),
        json!(app
            .env
            .get("PANEL_BIND")
            .cloned()
            .unwrap_or_else(|| "127.0.0.1".into())),
    );
    m.insert(
        "web_port".into(),
        json!(app.env.get("PANEL_PORT").cloned().unwrap_or_default()),
    );
    m.insert(
        "domain".into(),
        json!(app.env.get("DOMAIN").cloned().unwrap_or_default()),
    );
    m.insert(
        "https_port".into(),
        json!(app
            .env
            .get("HTTPS_PORT")
            .cloned()
            .unwrap_or_else(|| "443".into())),
    );
    // update source: /etc/kanki/repo, unless KANKI_REPO is set in the environment
    m.insert("update_repo".into(), json!(crate::admin::repo()));
    m.insert(
        "repo_env".into(),
        json!(std::env::var("KANKI_REPO")
            .map(|s| !s.is_empty())
            .unwrap_or(false)),
    );
    m.insert("endpoint_stale".into(), json!(endpoint_stale(&app).await));
    Json(Value::Object(m)).into_response()
}

/// The host of an address: "https://[2001:db8::1]:443/x" → "2001:db8::1", "vpn.example.com:51820" → "vpn.example.com",
/// a bare IPv6 stays whole (its colons are not a port)
pub(crate) fn host_part(a: &str) -> String {
    let a = a.trim();
    let a = a.split_once("://").map(|x| x.1).unwrap_or(a);
    let a = a.split(['/', '?', '#']).next().unwrap_or("");
    if let Some(r) = a.strip_prefix('[') {
        return r.split(']').next().unwrap_or("").to_string();
    }
    if a.matches(':').count() > 1 {
        return a.to_string();
    }
    a.split(':').next().unwrap_or("").to_string()
}

/// How long an answer of `endpoint_stale` is reused: the settings page asks it on every visit, and each answer
/// looks up every server's name
const STALE_TTL: i64 = 300;

/// (3.58.1) The default address (`endpoint`) points to no server of this panel: it resolves, but none of its
/// IPs is the IP of a VPN server, a tunnel server or the panel itself (an old server that is gone).
/// Unknown (no endpoint, does not resolve) = false: only a sure mismatch is shown.
/// 3.85: the names are looked up together (not one after another, 3 s each), IPv6 addresses are read whole, and
/// the answer is kept for `STALE_TTL` for the same address and servers.
async fn endpoint_stale(app: &App) -> bool {
    let ep = host_part(&app.db.get("endpoint"));
    if ep.is_empty() {
        return false;
    }
    let mut hosts: Vec<String> = Vec::new();
    for n in app.db.nodes() {
        hosts.push(host_part(&n.address));
        hosts.push(host_part(&n.endpoint));
    }
    for t in crate::agents::servers(app) {
        hosts.push(host_part(&crate::agents::host_of(app, &t.id)));
        if let Some(ip) = crate::agents::seen_ip(&t.id) {
            hosts.push(host_part(&ip));
        }
    }
    hosts.push(host_part(&crate::agents::host_of(app, "local")));
    for k in ["DOMAIN", "ENDPOINT"] {
        if let Some(h) = app.env.get(k) {
            hosts.push(host_part(h));
        }
    }
    let own = app.db.get("tun_local_addr");
    hosts.retain(|h| !h.is_empty() && *h != ep);
    hosts.sort();
    hosts.dedup();
    let key = format!("{}|{}|{}", ep, own.trim(), hosts.join(","));
    static CACHE: std::sync::Mutex<Option<(String, i64, bool)>> = std::sync::Mutex::new(None);
    let t = crate::util::now();
    if let Some((k, at, v)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if *k == key && t - at < STALE_TTL {
            return *v;
        }
    }
    async fn ips(h: String) -> Vec<std::net::IpAddr> {
        if h.len() > 253 {
            return vec![];
        }
        if let Ok(ip) = h.parse::<std::net::IpAddr>() {
            return vec![ip];
        }
        match tokio::time::timeout(
            std::time::Duration::from_secs(3),
            tokio::net::lookup_host((h.as_str(), 0)),
        )
        .await
        {
            Ok(Ok(a)) => a.map(|x| x.ip()).collect(),
            _ => vec![],
        }
    }
    let want = ips(ep).await;
    // an address that does not resolve now is not cached: it may be a passing DNS failure
    if want.is_empty() {
        return false;
    }
    let mut known: std::collections::HashSet<std::net::IpAddr> =
        futures_util::future::join_all(hosts.into_iter().take(200).map(ips))
            .await
            .into_iter()
            .flatten()
            .collect();
    // the panel's own public IP, as the agents see it
    if let Ok(ip) = host_part(&own).parse::<std::net::IpAddr>() {
        known.insert(ip);
    }
    let stale = !want.iter().any(|ip| known.contains(ip));
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, t, stale));
    stale
}

async fn settings_put(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "settings");
    // the update source decides which program runs as root: only a login session may change it
    if b.get("update_repo").is_some() {
        if let Err(r) = crate::auth::check_session(&app, &h) {
            return r;
        }
    }
    let Some(o) = b.as_object() else {
        return err(StatusCode::BAD_REQUEST, "an object of settings");
    };
    // every field is checked first: one refused field changes nothing
    let repo = match o.get("update_repo").and_then(|v| v.as_str()) {
        Some(r) => {
            let r = r
                .trim()
                .trim_start_matches("https://github.com/")
                .trim_end_matches('/')
                .trim_end_matches(".git");
            if !r.is_empty() && !valid_repo(r) {
                return err(
                    StatusCode::BAD_REQUEST,
                    "update source must look like owner/repo",
                );
            }
            Some(r.to_string())
        }
        None => None,
    };
    let mut put: Vec<(&str, String)> = vec![];
    for (k, v) in o {
        let Some(k) = SETTING_KEYS.iter().copied().find(|x| *x == k) else {
            continue;
        };
        let s = match v {
            Value::String(s) => s.clone(),
            Value::Bool(x) => {
                if *x {
                    "1".into()
                } else {
                    "0".into()
                }
            }
            other => other.to_string(),
        };
        // the masked value of a GET sent back as it was: the stored one stays
        if MASKED_SETTINGS.contains(&k) && s.starts_with(MASK) {
            continue;
        }
        match setting_value(k, v, &s) {
            Ok(x) => put.push((k, x)),
            Err(e) => return err(StatusCode::BAD_REQUEST, &format!("{}: {}", k, e)),
        }
    }
    if let Some(r) = &repo {
        let written = if r.is_empty() {
            match std::fs::remove_file("/etc/kanki/repo") {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            }
        } else {
            std::fs::create_dir_all("/etc/kanki")
                .and_then(|()| util::write_private("/etc/kanki/repo", &format!("{}\n", r)))
                .map_err(|e| e.to_string())
        };
        if let Err(e) = written {
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("cannot write /etc/kanki/repo: {}", e),
            );
        }
    }
    for (k, v) in put {
        app.db.set(k, &v);
    }
    spawn_sync(&app);
    Json(json!({ "ok": true })).into_response()
}

/// The value a setting is saved as, or why it is refused
pub(crate) fn setting_value(k: &str, raw: &Value, s: &str) -> Result<String, String> {
    let t = s.trim();
    // a value that ends up in a config file or a header never carries a line break or another control character
    if t.chars().any(|c| {
        c.is_control() && !matches!(k, "welcome" | "wallet_text" | "price_rules" | "pricing")
    }) {
        return Err("no line breaks or control characters".into());
    }
    let url = |t: &str| -> Result<String, String> {
        if t.is_empty() {
            return Ok(String::new());
        }
        let host = t
            .strip_prefix("https://")
            .map(|r| r.split(['/', '?', '#']).next().unwrap_or(""))
            .unwrap_or("");
        if t.len() > 300
            || host.is_empty()
            || t.chars()
                .any(|c| c.is_whitespace() || c == '"' || c == '<' || c == '>')
        {
            return Err("an https:// address".into());
        }
        Ok(t.trim_end_matches('/').to_string())
    };
    Ok(match k {
        "pricing" => {
            let v = match raw {
                Value::String(x) if x.trim().is_empty() => json!({}),
                Value::String(x) => {
                    serde_json::from_str::<Value>(x).map_err(|_| "not JSON".to_string())?
                }
                x => x.clone(),
            };
            crate::shop::parse(&v)
                .map_err(|e| format!("{} is out of range", e))?
                .to_json()
                .to_string()
        }
        // the DNS servers of every config: IP addresses only
        "dns" => {
            let ips: Vec<&str> = t
                .split(',')
                .map(|x| x.trim())
                .filter(|x| !x.is_empty())
                .collect();
            if ips.len() > 4 || ips.iter().any(|x| x.parse::<std::net::IpAddr>().is_err()) {
                return Err("up to 4 IP addresses, comma separated".into());
            }
            ips.join(", ")
        }
        "sub_base" | "zp_callback" | "app_link" | "win_link" => url(t)?,
        // the bot's name in invoices and messages
        "brand_name" => {
            if t.chars().count() > 32 {
                return Err("32 characters at most".into());
            }
            t.to_string()
        }
        // toman per dollar typed by the admin (used when no market answers): a price a market can really have
        "usd_rate" => {
            let n = t.replace([',', '٬'], "");
            if !n.is_empty() && !n.parse::<f64>().is_ok_and(crate::pay::usd_ok) {
                return Err("toman per dollar: 10,000 to 50,000,000".into());
            }
            n
        }
        // what Telegram pays for one Star, in dollars
        "star_usd" => {
            let n = t.replace(',', ".");
            if !n.is_empty()
                && !n
                    .parse::<f64>()
                    .is_ok_and(|x| x.is_finite() && x > 0.0005 && x < 1.0)
            {
                return Err("dollars per Star: between 0.0005 and 1".into());
            }
            n
        }
        "endpoint" => {
            if !t.is_empty() && !crate::twin::valid_host(t) {
                return Err("a domain or IP address".into());
            }
            t.to_string()
        }
        "mtu" => {
            if !t.is_empty() && !t.parse::<u16>().is_ok_and(|m| (576..=9000).contains(&m)) {
                return Err("576 to 9000".into());
            }
            t.to_string()
        }
        // 3.85: the numbers of the settings page: empty (the default) or a number in range, never text read as 0
        "mtu_budget" | "def_days" | "def_conns" | "autodel_hours" => {
            let (lo, hi) = match k {
                "mtu_budget" => (1300, 1500),
                "def_days" => (1, 36_500),
                "def_conns" => (0, 1000),
                _ => (1, 720),
            };
            if !t.is_empty() && !t.parse::<i64>().is_ok_and(|n| (lo..=hi).contains(&n)) {
                return Err(format!("{} to {}", lo, hi));
            }
            t.to_string()
        }
        "def_gb" => {
            if !t.is_empty()
                && !t
                    .parse::<f64>()
                    .is_ok_and(|n| n.is_finite() && (0.0..=100_000.0).contains(&n))
            {
                return Err("0 to 100000".into());
            }
            t.to_string()
        }
        "game_protocols" => t
            .split(',')
            .map(|x| x.trim())
            .filter(|x| matches!(*x, "wg" | "awg"))
            .collect::<Vec<_>>()
            .join(","),
        "v2ray_protocols" => {
            let v: Vec<&str> = t
                .split(',')
                .map(|x| x.trim())
                .filter(|x| matches!(*x, "xray" | "hy2"))
                .collect();
            if v.contains(&"xray") {
                v.join(",")
            } else {
                "xray".into()
            }
        }
        "wg_tunnel_on" => {
            if t == "0" {
                "0".into()
            } else {
                "1".into()
            }
        }
        "default_tier" => crate::access::Tier::parse(t)
            .ok_or("basic, pro or vip")?
            .as_str()
            .to_string(),
        // 3.78: the trade-in credit of a mid-cycle upgrade, a whole percent 0–100
        "upgrade_credit_pct" => match t
            .parse::<f64>()
            .ok()
            .filter(|x| x.is_finite() && (0.0..=100.0).contains(x))
        {
            Some(x) => (x.round() as i64).to_string(),
            None => return Err("0 to 100".into()),
        },
        _ => {
            if t.len() > 64 << 10 {
                return Err("too long".into());
            }
            t.to_string()
        }
    })
}

/// Automatic MTU: what every config and server gets, and why (`mtu.rs`)
async fn mtu_report(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    Json(crate::mtu::report(&app)).into_response()
}

async fn apply_endpoint_all(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    match app.db.exec("UPDATE nodes SET endpoint_mode='panel'", &[]) {
        Ok(_) => Json(json!({"ok": true})).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

// ============================================================ message for the Kanki app (shown by its robot)

/// The app message for this user, or None when there is none, it has run out, or it is meant for other users
fn app_msg(app: &App, username: &str) -> Option<Value> {
    let text = app.db.get("app_msg");
    if text.trim().is_empty() {
        return None;
    }
    let until: i64 = app.db.get("app_msg_until").parse().unwrap_or(0);
    if until > 0 && now() >= until {
        return None;
    }
    let to = app.db.get("app_msg_users");
    if !to.trim().is_empty()
        && !to
            .split(|c: char| c == ',' || c.is_whitespace())
            .any(|x| x.eq_ignore_ascii_case(username))
    {
        return None;
    }
    Some(json!({ "id": app.db.get("app_msg_id"), "text": text, "until": until }))
}

async fn app_msg_get(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    let until: i64 = app.db.get("app_msg_until").parse().unwrap_or(0);
    let text = app.db.get("app_msg");
    let active = !text.trim().is_empty() && (until == 0 || now() < until);
    Json(json!({ "text": text, "until": until, "users": app.db.get("app_msg_users"), "active": active, "now": now() })).into_response()
}

/// { text, minutes (0 = until removed), users ("" = everyone, or usernames separated by commas) }
async fn app_msg_put(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "settings");
    let text = b["text"].as_str().unwrap_or("").trim().to_string();
    if text.is_empty() {
        return err(StatusCode::BAD_REQUEST, "the message is empty");
    }
    if text.chars().count() > 500 {
        return err(
            StatusCode::BAD_REQUEST,
            "the message is longer than 500 characters",
        );
    }
    let minutes = b["minutes"].as_i64().unwrap_or(60).clamp(0, 60 * 24 * 30);
    let users: Vec<String> = b["users"]
        .as_str()
        .unwrap_or("")
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|x| !x.is_empty())
        .map(|x| x.to_string())
        .collect();
    if let Some(bad) = users.iter().find(|x| !valid_username(x)) {
        return err(StatusCode::BAD_REQUEST, &format!("not a username: {}", bad));
    }
    let until = if minutes == 0 {
        0
    } else {
        now() + minutes * 60
    };
    app.db.set("app_msg", &text);
    app.db.set("app_msg_until", &until.to_string());
    app.db.set("app_msg_users", &users.join(","));
    // a new id makes the app show it again even to users who closed the previous message
    app.db
        .set("app_msg_id", &format!("{}-{}", now(), rand_token(4)));
    Json(json!({ "ok": true, "until": until })).into_response()
}

async fn app_msg_delete(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    app.db.set("app_msg", "");
    app.db.set("app_msg_until", "0");
    Json(json!({ "ok": true })).into_response()
}

async fn plans_list(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    let v: Vec<Value> = app.db.with(|c| {
        // custom purchases (active = 2) are not plans the admin manages
        let mut s = c.prepare("SELECT id,name,COALESCE(days,0),COALESCE(gb,0),COALESCE(toman,0),COALESCE(usd,0),COALESCE(conns,1),COALESCE(active,1),COALESCE(countries,0),COALESCE(category,''),COALESCE(style,''),COALESCE(service,'vip'),COALESCE(badge,''),COALESCE(old_toman,0) FROM plans WHERE COALESCE(active,1)<>2 ORDER BY toman").unwrap();
        let rows: Vec<Value> = s.query_map([], |r| {
            Ok(json!({ "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "days": r.get::<_, i64>(2)?,
                "gb": r.get::<_, f64>(3)?, "toman": r.get::<_, i64>(4)?, "usd": r.get::<_, f64>(5)?,
                "conns": r.get::<_, i64>(6)?, "active": r.get::<_, i64>(7)? == 1, "countries": r.get::<_, i64>(8)?, "category": r.get::<_, String>(9)?,
                "style": r.get::<_, String>(10)?, "service": r.get::<_, String>(11)?, "badge": r.get::<_, String>(12)?, "old_toman": r.get::<_, i64>(13)? }))
        }).unwrap().filter_map(|x| x.ok()).collect();
        rows
    });
    Json(json!(v)).into_response()
}

/// A plan button colour the bot knows ('' = by users)
fn plan_style(s: &str) -> String {
    let s = s.trim();
    if ["success", "primary", "danger", "none"].contains(&s) {
        s.to_string()
    } else {
        String::new()
    }
}

/// Removes plans (one, or every one the admin lists: never a custom purchase or an upgrade, active 2); one a
/// purchase points at (`PLANS_IN_USE`) is only retired, so a payment approved later still finds its plan. Returns how
/// many plans it touched.
pub(crate) fn remove_plans(c: &rusqlite::Connection, only: Option<i64>) -> Result<usize, String> {
    let (cond, id) = match only {
        Some(id) => ("id=?1 AND COALESCE(active,1)<>2", id),
        None => ("COALESCE(active,1)<>2 AND ?1=?1", 0),
    };
    let used = crate::db::PLANS_IN_USE;
    let e = |x: rusqlite::Error| x.to_string();
    let n = c
        .execute(
            &format!(
                "UPDATE plans SET active=0 WHERE {} AND id IN ({})",
                cond, used
            ),
            [id],
        )
        .map_err(e)?;
    Ok(n + c
        .execute(
            &format!("DELETE FROM plans WHERE {} AND id NOT IN ({})", cond, used),
            [id],
        )
        .map_err(e)?)
}

/// A new plan from the admin's body, every field checked: (name, days, gb, toman, usd, conns, countries, category,
/// style, service)
pub(crate) type NewPlan = (String, i64, f64, i64, f64, i64, i64, String, String, String);

pub(crate) fn new_plan(b: &Value) -> Result<NewPlan, String> {
    let name: String = b["name"]
        .as_str()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("Plan")
        .chars()
        .take(80)
        .collect();
    let cat: String = b["category"]
        .as_str()
        .map(|s| s.trim())
        .unwrap_or_default()
        .chars()
        .take(40)
        .collect();
    let field = |k: &str, d: f64, max: f64| -> Result<f64, String> {
        match &b[k] {
            Value::Null => Ok(d),
            v => num(v)
                .filter(|x| x.is_finite() && (0.0..=max).contains(x))
                .ok_or_else(|| format!("{}: 0 to {}", k, max)),
        }
    };
    let days = days_of(field("days", 30.0, MAX_DAYS)?);
    let gb = gb_of(field("gb", 0.0, 100_000.0)?);
    let toman = field("toman", 0.0, 1_000_000_000.0)? as i64;
    let usd = (field("usd", 0.0, 100_000.0)? * 100.0).round() / 100.0;
    let conns = field("conns", 1.0, 100.0)?.max(1.0) as i64;
    let countries = field("countries", 0.0, 100.0)? as i64;
    if let Some(sv) = b["service"].as_str().filter(|s| !s.trim().is_empty()) {
        if crate::access::Tier::parse(sv).is_none() {
            return Err("service: basic, pro or vip".into());
        }
    }
    Ok((
        name,
        days,
        gb,
        toman,
        usd,
        conns,
        countries,
        cat,
        plan_style(b["style"].as_str().unwrap_or("")),
        plan_service(b["service"].as_str().unwrap_or("")),
    ))
}

pub(crate) fn insert_plan(c: &rusqlite::Connection, p: &NewPlan) -> Result<usize, String> {
    c.execute(
        "INSERT INTO plans(name,days,gb,toman,usd,conns,countries,active,category,style,service) VALUES(?1,?2,?3,?4,?5,?6,?7,1,?8,?9,?10)",
        rusqlite::params![p.0, p.1, p.2, p.3, p.4, p.5, p.6, p.7, p.8, p.9],
    )
    .map_err(|e| e.to_string())
}

/// The tier a plan sells (3.78): 'basic' (the V2Ray link), 'pro' (+ AmneziaVPN / WireGuard) or 'vip' (everything, the
/// default); the names before 3.78 ('v2ray', 'game') read as their tier
pub fn plan_service(s: &str) -> String {
    crate::access::Tier::of_service(s).as_str().to_string()
}

async fn plans_add(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "settings");
    let p = match new_plan(&b) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    match app.db.with(|c| insert_plan(c, &p)) {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// Smart plan builder: many plans at once (the panel computes the prices).
/// The listed plans of the shop's price list (V2Ray, gaming and VIP) in place of every plan on sale now
async fn plans_standard(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    let n = crate::shop::load_standard(&app.db);
    Json(json!({ "ok": true, "added": n })).into_response()
}

async fn plans_bulk(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "settings");
    // every plan checked first, then the old ones go and the new ones come in ONE transaction: a wrong plan changes nothing
    let list = b["plans"].as_array().cloned().unwrap_or_default();
    if list.len() > 200 {
        return err(StatusCode::BAD_REQUEST, "200 plans at most");
    }
    let mut plans = vec![];
    for (i, p) in list.iter().enumerate() {
        match new_plan(p) {
            Ok(p) => plans.push(p),
            Err(e) => return err(StatusCode::BAD_REQUEST, &format!("plan {}: {}", i + 1, e)),
        }
    }
    let rules = match b.get("rules") {
        None | Some(Value::Null) => None,
        Some(r) if r.is_object() && r.to_string().len() <= 64 << 10 => Some(r.to_string()),
        Some(_) => return err(StatusCode::BAD_REQUEST, "rules: a JSON object"),
    };
    let replace = b["replace"].as_bool() == Some(true);
    let res = app.db.immediate(|c| {
        if replace {
            remove_plans(c, None)?;
        }
        for p in &plans {
            insert_plan(c, p)?;
        }
        if let Some(r) = &rules {
            c.execute(
                "INSERT OR REPLACE INTO settings(k,v) VALUES('price_rules',?1)",
                [r],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(plans.len())
    });
    match res {
        Ok(n) => Json(json!({ "ok": true, "added": n })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// One plan edited (3.78: the Plans page edits a plan whole: title, GB, days, users, price, tier, active). Every field
/// is checked first, then all are written in one transaction: a wrong value changes nothing.
async fn plans_update(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<i64>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "settings");
    let mut sets: Vec<(&str, rusqlite::types::Value)> = vec![];
    use rusqlite::types::Value as Sv;
    if let Some(a) = b.get("active").filter(|v| !v.is_null()) {
        let Some(a) = a.as_bool() else {
            return err(StatusCode::BAD_REQUEST, "active: true or false");
        };
        sets.push(("active", Sv::Integer(a as i64)));
    }
    let money = |k: &str, max: f64| -> Result<Option<f64>, Response> {
        match b.get(k).filter(|v| !v.is_null()) {
            None => Ok(None),
            Some(v) => num(v)
                .filter(|x| (0.0..=max).contains(x))
                .map(Some)
                .ok_or_else(|| err(StatusCode::BAD_REQUEST, &format!("{}: 0 to {}", k, max))),
        }
    };
    match money("toman", 1_000_000_000.0) {
        Ok(Some(t)) => sets.push(("toman", Sv::Integer(t as i64))),
        Ok(None) => {}
        Err(r) => return r,
    }
    match money("old_toman", 1_000_000_000.0) {
        Ok(Some(t)) => sets.push(("old_toman", Sv::Integer(t as i64))),
        Ok(None) => {}
        Err(r) => return r,
    }
    match money("usd", 100_000.0) {
        Ok(Some(u)) => sets.push(("usd", Sv::Real((u * 100.0).round() / 100.0))),
        Ok(None) => {}
        Err(r) => return r,
    }
    match money("gb", 100_000.0) {
        Ok(Some(g)) => sets.push(("gb", Sv::Real(gb_of(g).max(0.0)))),
        Ok(None) => {}
        Err(r) => return r,
    }
    match money("days", days_of(MAX_DAYS) as f64) {
        Ok(Some(d)) => sets.push(("days", Sv::Integer(days_of(d)))),
        Ok(None) => {}
        Err(r) => return r,
    }
    match money("conns", 100.0) {
        Ok(Some(c)) => sets.push(("conns", Sv::Integer(c.max(1.0) as i64))),
        Ok(None) => {}
        Err(r) => return r,
    }
    if let Some(cat) = b["category"].as_str() {
        sets.push(("category", Sv::Text(cat.trim().chars().take(40).collect())));
    }
    if let Some(st) = b["style"].as_str() {
        sets.push(("style", Sv::Text(plan_style(st))));
    }
    if let Some(sv) = b["service"].as_str() {
        if crate::access::Tier::parse(sv).is_none() {
            return err(StatusCode::BAD_REQUEST, "service: basic, pro or vip");
        }
        sets.push(("service", Sv::Text(plan_service(sv))));
    }
    if let Some(x) = b["badge"].as_str() {
        sets.push(("badge", Sv::Text(x.trim().chars().take(30).collect())));
    }
    if let Some(nm) = b["name"]
        .as_str()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        sets.push(("name", Sv::Text(nm.chars().take(80).collect())));
    }
    let res = app.db.immediate(|c| {
        // custom purchases and upgrades (active 2) are not plans the admin edits
        let ok: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM plans WHERE id=?1 AND COALESCE(active,1)<>2",
                [id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if ok != 1 {
            return Err("not found".into());
        }
        for (col, v) in &sets {
            // the column names are the fixed literals above, never the request's
            c.execute(
                &format!("UPDATE plans SET {}=?1 WHERE id=?2", col),
                rusqlite::params![v, id],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    });
    match res {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) if e == "not found" => err(StatusCode::NOT_FOUND, "unknown plan"),
        Err(e) => {
            eprintln!("plans: plan {} not saved: {}", id, e);
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the plan could not be saved",
            )
        }
    }
}

/// Rename a plan category (from = "" renames the uncategorised plans, to = "" removes the category).
async fn plans_cat_rename(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "settings");
    let from = b["from"].as_str().unwrap_or("").trim().to_string();
    let to = b["to"].as_str().unwrap_or("").trim().to_string();
    let to: String = to.chars().take(40).collect();
    match app.db.exec(
        "UPDATE plans SET category=?1 WHERE COALESCE(category,'')=?2 AND COALESCE(active,1)<>2",
        &[&to, &from],
    ) {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn plans_delete(State(app): St, h: HeaderMap, Path(id): Path<i64>) -> Response {
    guard!(app, h, "settings");
    match app.db.immediate(|c| remove_plans(c, Some(id))) {
        Ok(0) => err(StatusCode::NOT_FOUND, "unknown plan"),
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn force_sync(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    sync::sync_all(&app).await;
    Json(json!({ "ok": true })).into_response()
}

// ============================================================ subscription page (Kanki app)

/// "<prefix>-<id>-<code>": new links use the kanki prefix, links made by older versions keep working
pub(crate) fn parse_code(code: &str) -> Option<(i64, String)> {
    let (prefix, rest) = code.split_once('-')?;
    if prefix.is_empty() || !prefix.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let (id, c) = rest.split_once('-')?;
    Some((id.parse().ok()?, c.to_string()))
}

fn hy2_uri(app: &App, u: &User, n: &Node) -> Option<String> {
    hy2_link(app, u, n, None)
}

/// The Hysteria2 link, straight to the server or through its tunnel (`tw`)
fn hy2_link(app: &App, u: &User, n: &Node, tw: Option<&crate::twin::Twin>) -> Option<String> {
    let info = node_info(n);
    let port = info["hy2_port"].as_str().unwrap_or("");
    // a server whose Hysteria2 is switched off (or not run by its role), or an account that is not active, gives
    // no Hysteria2 link
    if !u.active()
        || port.is_empty()
        || !u.has_proto("hy2")
        || crate::cores::is_off(app, &n.id, "hy2")
    {
        return None;
    }
    let mut q = vec![];
    let mut sni = info["hy2_sni"].as_str().unwrap_or("").to_string();
    // through the tunnel the address is the Iran one: the certificate is still the server's own name
    let ep = endpoint(app, n);
    if sni.is_empty()
        && tw.is_some()
        && ep.parse::<std::net::IpAddr>().is_err()
        && !ep.contains(':')
    {
        sni = ep.clone();
    }
    if !sni.is_empty() {
        q.push(format!("sni={}", sni));
    }
    if info["hy2_insecure"].as_str() == Some("1") {
        q.push("insecure=1".into());
    }
    let obfs = info["hy2_obfs"].as_str().unwrap_or("");
    if !obfs.is_empty() {
        q.push(format!("obfs=salamander&obfs-password={}", pct(obfs)));
    }
    let (addr, name) = match tw {
        Some(t) => (
            t.addr(t.port(app, port.parse().unwrap_or(0), false)),
            format!("{} (Tunnel)", n.name),
        ),
        None => (host_port(&ep, port), n.name.clone()),
    };
    // no empty "?": some iPhone apps (V2Box, Streisand) refuse a link that ends its address with "/?#"
    let query = if q.is_empty() {
        String::new()
    } else {
        format!("?{}", q.join("&"))
    };
    Some(format!(
        "hysteria2://{}@{}/{}#{}",
        pct(&crate::creds::hy2_pass(u)),
        addr,
        query,
        pct(&name)
    ))
}

/// `host:port`; an IPv6 address goes in brackets, or the apps read its last group as the port
fn host_port(host: &str, port: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{}]:{}", host, port)
    } else {
        format!("{}:{}", host, port)
    }
}

pub fn user_nodes(app: &App, u: &User) -> Vec<Node> {
    app.db
        .nodes()
        .into_iter()
        .filter(|n| n.usable() && app.db.serves(u, n, app.db.drain_keep(n).as_ref()))
        .collect()
}

/// Which protocols this user can actually use on this node. WireGuard only when the server is
/// reached through a tunnel: plain WireGuard straight to a server abroad does not pass in Iran.
pub fn node_protos(app: &App, u: &User, n: &Node) -> Vec<&'static str> {
    let info = node_info(n);
    let mut v = vec![];
    let has = |k: &str| info[k].as_str().map(|s| !s.is_empty()).unwrap_or(false);
    let on = |c: &str| !crate::cores::is_off(app, &n.id, c);
    if u.has_proto("wg") && has("wg_pub") && on("wg") && crate::direct::through_tunnel(app, n) {
        v.push("wireguard");
    }
    if u.has_proto("awg") && has("awg_pub") && on("awg") {
        v.push("amneziawg");
    }
    if u.has_proto("hy2") && has("hy2_port") && on("hy2") {
        v.push("hysteria2");
    }
    v
}

/// What a server's second entry (its configs through the tunnel) offers this user: each protocol whose
/// core has an Iran address (its own, or the server's tunnel on the Servers page).
/// WireGuard is here even when the main entry has none: through the tunnel it passes.
pub fn twin_protos(app: &App, u: &User, n: &Node) -> Vec<&'static str> {
    let info = node_info(n);
    let has = |k: &str| info[k].as_str().map(|s| !s.is_empty()).unwrap_or(false);
    // each core through its own Iran address, else the server's; none when the main entry already points at
    // that same address (its configs would be listed twice)
    let main = crate::direct::through_tunnel(app, n).then(|| host_of_endpoint(&endpoint(app, n)));
    let tun = |c: &str| {
        crate::twin::of_node_core(app, n, c)
            .is_some_and(|t| main.as_deref() != Some(host_of_endpoint(&t.host).as_str()))
    };
    let mut v = vec![];
    let on = |c: &str| !crate::cores::is_off(app, &n.id, c);
    // plain WireGuard through the Iran tunnel can be switched off for everyone (3.58.1): from abroad its handshake
    // was not answered while AmneziaWG on the same tunnel was (Iran's filtering of plain WireGuard is the likely cause)
    let wg_tunnel = app.db.get("wg_tunnel_on") != "0";
    if u.has_proto("wg") && has("wg_pub") && on("wg") && wg_tunnel && tun("wg") {
        v.push("wireguard");
    }
    if u.has_proto("awg") && has("awg_pub") && on("awg") && tun("awg") {
        v.push("amneziawg");
    }
    if u.has_proto("hy2") && has("hy2_port") && on("hy2") && tun("hy2") {
        v.push("hysteria2");
    }
    v
}

/// The host of an endpoint («host», «host:port», «[v6]:port»), lowercased, for telling two addresses apart
pub fn host_of_endpoint(ep: &str) -> String {
    let ep = ep.trim();
    let h = if let Some(r) = ep.strip_prefix('[') {
        r.split(']').next().unwrap_or("")
    } else if ep.matches(':').count() == 1 {
        ep.split(':').next().unwrap_or("")
    } else {
        ep
    };
    h.trim_end_matches('.').to_ascii_lowercase()
}

/// { protocol: "tunnel" | "direct" } of one subscription entry (`twin`: the copies through the tunnel)
fn via_proto(app: &App, n: &Node, protos: &[&str], twin: bool) -> Value {
    let ep = if crate::direct::through_tunnel(app, n) {
        "tunnel"
    } else {
        "direct"
    };
    let m: serde_json::Map<String, Value> = protos
        .iter()
        .map(|p| (p.to_string(), json!(if twin { "tunnel" } else { ep })))
        .collect();
    Value::Object(m)
}

/// The name of a server's second entry in the app
pub fn twin_name(app: &App, n: &Node) -> String {
    crate::twin::name_of_node(app, n).unwrap_or_else(|| crate::twin::named(&n.name, ""))
}

/// id of the second (through the tunnel) entry of a server in the subscription data
pub const TUNNEL_SUFFIX: &str = "@tunnel";

fn sub_data(app: &App, u: &User) -> Value {
    let mut nodes: Vec<Value> = vec![];
    for n in user_nodes(app, u).iter() {
        let main = node_protos(app, u, n);
        let mut v = json!({
            "id": n.id, "name": n.name, "main": n.id == "local", "protocols": main,
            "hy2": hy2_uri(app, u, n),
            // MIX+ is gone: always empty, kept for apps that still read the list
            "kcore": [],
        });
        // the real exit of this server's configs (a tunnel endpoint is in Iran; the traffic leaves here)
        if let (Some(o), Some(e)) = (
            v.as_object_mut(),
            crate::exitgeo::fields(app, &n.id).as_object(),
        ) {
            o.extend(e.clone());
        }
        // each protocol of this entry: "tunnel" when its config points at an Iran entry, "direct" when at the
        // server itself (the app labels them)
        v["via_proto"] = via_proto(app, n, main.as_slice(), false);
        // AmneziaWG: whether its endpoint goes through the tunnel or straight to the server, and the address
        // of the second, direct config ("" = none; the app no longer guesses it from the server's name)
        if v["protocols"]
            .as_array()
            .map(|a| a.iter().any(|p| p == "amneziawg"))
            .unwrap_or(false)
        {
            let (via, direct) = crate::direct::awg(app, n);
            v["awg_via"] = json!(via);
            v["awg_direct"] = json!(direct);
        }
        // the configs through the tunnel are the server's second entry, so every app lists them as a server
        // of their own; "via" and "parent" tell a newer app they are the
        // tunnel configs of that server
        let tp = twin_protos(app, u, n);
        if !tp.is_empty() {
            let tw = crate::twin::of_node_core(app, n, "hy2");
            let mut e = v.clone();
            e["id"] = json!(format!("{}{}", n.id, TUNNEL_SUFFIX));
            e["name"] = json!(twin_name(app, n));
            e["main"] = json!(false);
            e["protocols"] = json!(tp);
            e["hy2"] = if tp.contains(&"hysteria2") {
                json!(hy2_link(app, u, n, tw.as_ref()))
            } else {
                Value::Null
            };
            e["via"] = json!("tunnel");
            e["via_proto"] = via_proto(app, n, &tp, true);
            e["parent"] = json!(n.id);
            if let Some(o) = e.as_object_mut() {
                o.remove("awg_via");
                o.remove("awg_direct");
            }
            // its AmneziaWG goes through the tunnel and has no direct copy (the main entry is the direct one)
            if tp.contains(&"amneziawg") {
                e["awg_via"] = json!("tunnel");
                e["awg_direct"] = json!("");
            }
            nodes.push(v.clone());
            nodes.push(e);
        } else {
            nodes.push(v.clone());
        }
    }
    json!({
        "id": u.id, "username": u.username, "sub": u.sub_code(),
        // 3.71: the account's plan, so the page shows only that plan's sections
        "tier": u.tier().as_str(), "tier_name": u.tier().label(),
        // the hashed form of the code (3.65): the links to copy into other apps carry this, not the code
        "sub_hash": crate::sublink::hash_of(app, u), "status": u.status(), "active": u.active(),
        "limit_gb": u.limit_gb, "used_gb": u.used_gb(), "expires_ts": u.expires_at, "created_ts": u.created_at,
        "online": u.online, "max_conn": u.max_conn, "last_seen_ts": u.last_seen,
        "panel_name": app.db.get("panel_name"), "version": crate::VERSION, "nodes": nodes,
        "support": app.db.get("support"), "app_link": app.db.get("app_link"),
        // the app's install files uploaded in the panel (download addresses for this subscriber)
        "apps": crate::apps::sub_info(app, &u.sub_code()),
        "logo": app.db.get("logo"),
        // the subscription link's base when an Iran server serves it (empty = the page's own address)
        "sub_base": crate::subiran::origin(app).unwrap_or_default(),
        "app_msg": app_msg(app, &u.username),
        // Xray share links of this user (Null = no Xray)
        "xray": crate::xray::panel::sub_info(app, u),
    })
}

/// One protocol of one server on the subscription page (`tunnel`: its copy through the server's tunnel)
fn proto_row(app: &App, u: &User, n: &Node, p: &str, tunnel: bool) -> String {
    let sub = u.sub_code();
    let (title, letter) = match p {
        "wireguard" => ("WireGuard", "W"),
        "amneziawg" => ("AmneziaWG", "A"),
        _ => ("Hysteria2", "H"),
    };
    let node = format!("{}{}", esc(&n.id), if tunnel { TUNNEL_SUFFIX } else { "" });
    let base = format!("/api/config/{}/{}?sub={}&amp;node={}", u.id, p, sub, node);
    let mut btns = String::new();
    match p {
        "hysteria2" => {
            let tw = if tunnel {
                crate::twin::of_node_core(app, n, "hy2")
            } else {
                None
            };
            if let Some(hu) = hy2_link(app, u, n, tw.as_ref()) {
                // 3.71: never the link itself in the page (it carries the password and obfs-password): a masked
                // form to read, and the copy button fetches the link when it is tapped
                btns.push_str(&format!(
                    "<code class=\"uri\">{}</code>",
                    esc(&mask_uri(&hu))
                ));
                btns.push_str(&format!("<button class=\"b2\" data-act=\"copy\" data-fetch=\"/api/config/{}/{}?sub={}&amp;node={}\" data-i18n=\"copy_uri\">Copy URI</button>", u.id, p, sub, node));
                btns.push_str(&format!("<button class=\"b2\" data-act=\"qr\" data-url=\"/api/config/{}/{}/qr?sub={}&amp;node={}\" data-i18n=\"qr\">QR Code</button>", u.id, p, sub, node));
            }
        }
        _ => {
            btns.push_str(&format!(
                "<a class=\"btn\" href=\"{}\" data-i18n=\"dl_conf\">Download config</a>",
                base
            ));
            btns.push_str(&format!("<button class=\"b2\" data-act=\"info\" data-url=\"{}\" data-i18n=\"show_info\">Show info</button>", base));
            btns.push_str(&format!("<button class=\"b2\" data-act=\"qr\" data-url=\"/api/config/{}/{}/qr?sub={}&amp;node={}\" data-i18n=\"qr\">QR Code</button>", u.id, p, sub, node));
            if p == "wireguard" {
                btns.push_str(&format!("<button class=\"b2\" data-act=\"uri\" data-url=\"/api/config/{}/{}/uri?sub={}&amp;node={}\" data-i18n=\"get_uri\">Get URI</button>", u.id, p, sub, node));
            }
        }
    }
    format!(
        "<div class=\"row proto\" data-proto=\"{p}\"><div class=\"ph\"><i class=\"pl pl-{p}\">{l}</i><div><b>{t}</b><small>{p}</small></div></div><div class=\"acts\">{b}</div></div>",
        p = p, l = letter, t = title, b = btns
    )
}

/// The user of a subscription code, or the "unknown code" answer
fn sub_user(app: &App, code: &str) -> Result<User, Response> {
    parse_code(code)
        .and_then(|(id, c)| app.db.user_by_code(id, &c))
        .ok_or_else(crate::devices::miss)
}

async fn sub_page(State(app): St, Path(code): Path<String>, h: HeaderMap) -> Response {
    let u = match sub_user(&app, &code) {
        Ok(u) => u,
        Err(r) => return r,
    };
    crate::devices::note(&app, &u, &h);
    // the Kanki app's answer is sealed (it reads the data block of this page; its direct WireGuard is only there)
    let r = sub_page_of(&app, &u, crate::devices::wants_seal(&h));
    crate::devices::reply(&h, &code, r).await
}

fn sub_page_of(app: &App, u: &User, sealed: bool) -> Response {
    // 3.77: a browser gets the account page (sub.html); the Kanki app (sealed) keeps the page it reads
    if !sealed {
        return web_page(app, u);
    }
    let sub = u.sub_code();
    // server-rendered config links keep the exact URL format the Kanki Android app reads
    let mut nodes_html = String::new();
    for n in user_nodes(app, u) {
        let main = node_protos(app, u, &n);
        let rows: String = main
            .into_iter()
            .map(|p| proto_row(app, u, &n, p, false))
            .collect();
        if !rows.is_empty() {
            nodes_html.push_str(&format!(
                "<section class=\"node\" data-node=\"{}\"><h3>{}<small data-i18n=\"{}\"></small></h3>{}</section>",
                esc(&n.id), esc(&n.name), if n.id == "local" { "main_server" } else { "node" }, rows
            ));
        }
        // the configs through the server's tunnel: its second entry, under its own heading (the app names
        // each config by the last heading before it)
        let rows: String = twin_protos(app, u, &n)
            .into_iter()
            .map(|p| proto_row(app, u, &n, p, true))
            .collect();
        if !rows.is_empty() {
            nodes_html.push_str(&format!(
                "<section class=\"node\" data-node=\"{}{}\" data-via=\"tunnel\"><h3>{}<small data-i18n=\"tunnel\"></small></h3>{}</section>",
                esc(&n.id), TUNNEL_SUFFIX, esc(&twin_name(app, &n)), rows
            ));
        }
    }
    // Xray links (copy / QR)
    let xl = crate::xray::panel::user_links(app, u);
    if !xl.is_empty() {
        let mut rows = String::new();
        for (i, (name, l)) in xl.iter().enumerate() {
            let proto = l.split("://").next().unwrap_or("xray").to_uppercase();
            rows.push_str(&format!(
                "<div class=\"row proto\" data-proto=\"xray\"><div class=\"ph\"><i class=\"pl pl-xray\">X</i><div><b>{}</b><small>{}</small></div></div><div class=\"acts\"><code class=\"uri\">{}</code><button class=\"b2\" data-act=\"copy\" data-fetch=\"/sub/{}/xl/{}\" data-i18n=\"copy_uri\">Copy URI</button><button class=\"b2\" data-act=\"qr\" data-url=\"/sub/{}/xqr/{}\" data-i18n=\"qr\">QR Code</button></div></div>",
                esc(if name.is_empty() { &proto } else { name }), esc(&proto), esc(&mask_uri(l)), sub, i, sub, i
            ));
        }
        nodes_html.push_str(&format!(
            "<section class=\"node\" data-node=\"xray\"><h3>Xray</h3>{}</section>",
            rows
        ));
    }
    let data = script_json(&sub_data(app, u));
    // one pass over the template: a value that holds «{{…}}» (a server's name) is never filled in again
    let page = fill(
        include_str!("../../assets/sub/app-page.html"),
        &[
            ("TITLE", esc(&u.username)),
            ("SUB", esc(&sub)),
            ("STATUS", u.status().to_string()),
            ("EXP", iso(u.expires_at)),
            ("LIM", format!("{:.6}", u.limit_gb)),
            ("USED", format!("{:.6}", u.used_gb())),
            ("NODES", nodes_html),
            ("DATA", data),
        ],
    );
    ([(header::CACHE_CONTROL, "no-store")], Html(page)).into_response()
}

/// 3.77: the browser's account page (`assets/sub/sub.html`): a summary card and three folds (one open at a time) —
/// V2Ray (Xray · Hysteria2) by country, the AmneziaVPN backup, the WireGuard files. Never Kanki DNS (the
/// Kanki app's own, reached with its activation code), never a raw data dump, never a link with a secret in the markup:
/// every copy fetches its text when it is tapped.
fn web_page(app: &App, u: &User) -> Response {
    let page = fill(
        include_str!("../../assets/sub/sub.html"),
        &[
            ("TITLE", esc(&u.username)),
            ("SUB", esc(&u.sub_code())),
            ("DATA", script_json(&web_data(app, u))),
            ("V", crate::VERSION.to_string()),
        ],
    );
    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::CONTENT_SECURITY_POLICY, SUB_CSP),
        ],
        Html(page),
    )
        .into_response()
}

/// The exit country's English name for the page («Germany»; the code when it is not in the list)
fn country_label(cc: &str) -> String {
    let c = cc.trim().to_ascii_uppercase();
    match c.as_str() {
        "" => "Server".into(),
        "NL" => "Netherlands".into(),
        "GB" => "United Kingdom".into(),
        "CH" => "Switzerland".into(),
        "SA" => "Saudi Arabia".into(),
        "HK" => "Hong Kong".into(),
        "MK" => "North Macedonia".into(),
        _ => wg_country(&c).map(|x| x.to_string()).unwrap_or(c),
    }
}

/// The V2Ray links of an account by exit country, in the order they first come: one Hysteria2 link a server
/// (through its tunnel when it has one, as `v2_links`) and every Xray link
pub(crate) fn v2_groups(app: &App, u: &User) -> Vec<(String, Vec<String>)> {
    let mut g: Vec<(String, Vec<String>)> = vec![];
    let mut push = |cc: String, l: String| match g.iter_mut().find(|x| x.0 == cc) {
        Some(x) => x.1.push(l),
        None => g.push((cc, vec![l])),
    };
    for n in user_nodes(app, u) {
        let tw = crate::twin::of_node_core(app, &n, "hy2");
        let hy = if twin_protos(app, u, &n).contains(&"hysteria2") {
            hy2_link(app, u, &n, tw.as_ref())
        } else {
            None
        };
        if let Some(l) = hy.or_else(|| hy2_uri(app, u, &n)) {
            push(crate::exitgeo::cc(app, &n.id).to_ascii_uppercase(), l);
        }
    }
    for (l, cc, _) in crate::xray::panel::user_links_geo(app, u) {
        push(cc.to_ascii_uppercase(), l);
    }
    g
}

/// What the browser's page shows, and nothing more: the account's summary, the V2Ray countries (a count, never a
/// link), each WireGuard / AmneziaWG file (its readable name, route and fetch address) and whether a backup exists
pub(crate) fn web_data(app: &App, u: &User) -> Value {
    let sub = u.sub_code();
    // 3.80: a country is its Persian name and how many servers it has (no core names on the page)
    let v2: Vec<Value> = v2_groups(app, u).into_iter().enumerate().map(|(i, (cc, links))| json!({
        "i": i, "cc": cc, "flag": crate::amnezia::flag(&cc), "country": country_label(&cc), "fa": country_fa(&cc), "n": links.len(),
    })).collect();
    let mut wg: Vec<Value> = vec![];
    for n in user_nodes(app, u) {
        let cc = crate::exitgeo::cc(app, &n.id).to_ascii_uppercase();
        for tunnel in [false, true] {
            let has = if tunnel {
                twin_protos(app, u, &n)
            } else {
                node_protos(app, u, &n)
            };
            for p in ["wireguard", "amneziawg"] {
                if !has.contains(&p) {
                    continue;
                }
                let iran = tunnel || crate::direct::through_tunnel(app, &n);
                let node = format!("{}{}", n.id, if tunnel { TUNNEL_SUFFIX } else { "" });
                wg.push(json!({
                    "file": conf_file_name_via(app, u, &n, p, tunnel), "proto": if p == "amneziawg" { "AWG" } else { "WG" },
                    "cc": cc, "flag": crate::amnezia::flag(&cc), "country": country_label(&cc), "fa": country_fa(&cc), "iran": iran,
                    "path": format!("/api/config/{}/{}", u.id, p), "q": format!("sub={}&node={}", sub, pct(&node)),
                }));
            }
        }
    }
    // 3.82: each tier only its own: V2Ray (basic) · the AmneziaVPN backup and the WireGuard files (pro) · the Kanki
    // app's code (vip); an account from before keeps what 3.81 showed it (`User::shows_*`)
    let (show_v2, show_wg, vip) = (u.shows_v2(), u.shows_wg(), u.shows_code());
    let backup = show_wg && (u.has_proto("wg") || u.has_proto("awg") || u.has_proto("xray"));
    if !show_wg {
        wg.clear();
    }
    let v2 = if show_v2 { v2 } else { vec![] };
    json!({
        "sub": sub, "username": u.username, "status": u.status(), "active": u.active(),
        "tier": u.tier().as_str(), "tier_name": u.tier().label(), "strict": u.strict,
        "sections": { "v2ray": show_v2, "amnezia": backup, "wg": !wg.is_empty() },
        "limit_gb": u.limit_gb, "used_gb": (u.used_gb() * 100.0).round() / 100.0, "expires_ts": u.expires_at, "max_conn": u.max_conn,
        "brand": "KANKI VPN", "support": app.db.get("support"),
        // the link to copy: the hashed one (never the code in a URL), on the Iran host when one serves it
        "link": format!("{}/sub/h/{}", sub_origin(app), crate::sublink::hash_of(app, u)),
        "v2": v2, "wg": wg, "amnezia": backup,
        // 3.80: VIP only — the Kanki app's activation code and its Android file (the panel's own upload through the
        // subscriber's code, else the admin's https download link); "" for PRO and BASIC
        "code": if vip { u.sub_code() } else { String::new() },
        "apk": if vip { kanki_apk(app, u) } else { String::new() },
        "win": if vip { kanki_win(app, u) } else { String::new() },
    })
}

/// 3.82: the Kanki app's Windows download for a subscriber: the uploaded installer through their code, else the
/// admin's own `https://` link; "" with neither
pub(crate) fn kanki_win(app: &App, u: &User) -> String {
    if crate::apps::list(app)
        .into_iter()
        .any(|f| f.abi == "windows" && !f.tg_only)
    {
        return format!("/sub/{}/app/windows", u.sub_code());
    }
    safe_link(&app.db.get("win_link"))
}

/// The Kanki app's Android download for a subscriber: the uploaded 64-bit (else universal) build through their code,
/// else the admin's own `https://` download link; "" with neither
fn kanki_apk(app: &App, u: &User) -> String {
    let files: Vec<crate::apps::AppFile> = crate::apps::list(app)
        .into_iter()
        .filter(|f| !f.tg_only)
        .collect();
    if let Some(abi) = ["arm64-v8a", "universal"]
        .iter()
        .find(|abi| files.iter().any(|f| f.abi == **abi))
    {
        return format!("/sub/{}/app/{}", u.sub_code(), abi);
    }
    app_link(app)
}

/// The admin's own Android download link (`app_link`) when it is a plain `https://` URL; "" otherwise
pub(crate) fn app_link(app: &App) -> String {
    safe_link(&app.db.get("app_link"))
}

/// A link shown to customers: `https://`, short, nothing that breaks out of an attribute or a message
fn safe_link(l: &str) -> String {
    let l = l.trim();
    if l.starts_with("https://")
        && l.len() <= 300
        && !l.chars().any(|c| {
            c.is_whitespace() || c.is_control() || c == '"' || c == '<' || c == '>' || c == '\''
        })
    {
        l.to_string()
    } else {
        String::new()
    }
}

/// 3.82: the exit countries of the servers that serve a tier (enabled, taking users, tagged for the tier in
/// `allowed_tiers` and running at least one of its cores), each once, in the panel's order: (code, flag, Persian name)
pub(crate) fn tier_locations(app: &App, t: crate::access::Tier) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = vec![];
    for n in app.db.nodes() {
        let role = n.role();
        if !n.enabled
            || !role.serves_users()
            || !n.takes(t)
            || !t.strict_protocols().iter().any(|p| role.allows(p))
        {
            continue;
        }
        let cc = crate::exitgeo::cc(app, &n.id).to_ascii_uppercase();
        if cc.len() != 2 || cc == "IR" || out.iter().any(|x| x.0 == cc) {
            continue;
        }
        out.push((cc.clone(), crate::amnezia::flag(&cc), country_fa(&cc)));
    }
    out
}

/// 3.80: the exit country's Persian name for the page («هلند»; its English name when it is not in the list)
pub(crate) fn country_fa(cc: &str) -> String {
    const C: &[(&str, &str)] = &[
        ("TR", "ترکیه"),
        ("DE", "آلمان"),
        ("NL", "هلند"),
        ("SE", "سوئد"),
        ("GB", "انگلیس"),
        ("FI", "فنلاند"),
        ("FR", "فرانسه"),
        ("US", "آمریکا"),
        ("CA", "کانادا"),
        ("AE", "امارات"),
        ("IR", "ایران"),
        ("AM", "ارمنستان"),
        ("RU", "روسیه"),
        ("PL", "لهستان"),
        ("AT", "اتریش"),
        ("CH", "سوئیس"),
        ("IT", "ایتالیا"),
        ("ES", "اسپانیا"),
        ("RO", "رومانی"),
        ("BG", "بلغارستان"),
        ("LV", "لتونی"),
        ("LT", "لیتوانی"),
        ("EE", "استونی"),
        ("NO", "نروژ"),
        ("DK", "دانمارک"),
        ("CZ", "چک"),
        ("HU", "مجارستان"),
        ("GR", "یونان"),
        ("CY", "قبرس"),
        ("GE", "گرجستان"),
        ("AZ", "آذربایجان"),
        ("KZ", "قزاقستان"),
        ("JP", "ژاپن"),
        ("SG", "سنگاپور"),
        ("HK", "هنگ‌کنگ"),
        ("IN", "هند"),
        ("PT", "پرتغال"),
        ("BE", "بلژیک"),
        ("IE", "ایرلند"),
        ("LU", "لوکزامبورگ"),
        ("UA", "اوکراین"),
        ("RS", "صربستان"),
        ("QA", "قطر"),
        ("OM", "عمان"),
        ("IQ", "عراق"),
        ("BH", "بحرین"),
        ("SA", "عربستان"),
        ("KR", "کره جنوبی"),
        ("AU", "استرالیا"),
        ("MD", "مولداوی"),
        ("IS", "ایسلند"),
        ("SK", "اسلواکی"),
        ("SI", "اسلوونی"),
        ("HR", "کرواسی"),
        ("AL", "آلبانی"),
        ("MK", "مقدونیه"),
    ];
    let c = cc.trim().to_ascii_uppercase();
    match C.iter().find(|x| x.0 == c) {
        Some(x) => x.1.to_string(),
        None if c.is_empty() => "سرور".into(),
        None => country_label(&c),
    }
}

/// GET /sub/:code/v2all: every V2Ray link of the account (every country), one a line — plain `vless://` / `hy2://` /
/// … URIs, never JSON or base64 — the page's «کپی همه کانفیگ‌ها»: pasted once, a V2Ray client imports them all. The
/// account's tier and server tags decide which servers are in it (`user_nodes`, as every other builder).
async fn sub_v2_all(State(app): St, Path(code): Path<String>) -> Response {
    let u = match sub_user(&app, &code) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let all: Vec<String> = v2_groups(&app, &u)
        .into_iter()
        .flat_map(|(_, l)| l)
        .collect();
    if all.is_empty() {
        return (StatusCode::NOT_FOUND, "no V2Ray config").into_response();
    }
    (
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        all.join("\n"),
    )
        .into_response()
}

/// GET /sub/:code/v2c/:i: every V2Ray link (Xray and Hysteria2) of the account's i-th country, one a line (the
/// page's «کپی» of that country; the links are never in the page itself)
async fn sub_v2_country(State(app): St, Path((code, i)): Path<(String, usize)>) -> Response {
    let u = match sub_user(&app, &code) {
        Ok(u) => u,
        Err(r) => return r,
    };
    match v2_groups(&app, &u).into_iter().nth(i) {
        Some((_, links)) => (
            [
                (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            links.join("\n"),
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

/// GET /sub/:code/qr: the QR code of the account's one subscription link (the page's «QR»)
async fn sub_link_qr(State(app): St, Path(code): Path<String>) -> Response {
    let u = match sub_user(&app, &code) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let link = format!(
        "{}/sub/h/{}",
        sub_origin(&app),
        crate::sublink::hash_of(&app, &u)
    );
    match util::qr_svg(&link) {
        Some(svg) => (
            [
                (header::CONTENT_TYPE, "image/svg+xml".to_string()),
                (header::CACHE_CONTROL, "no-store".to_string()),
            ],
            svg,
        )
            .into_response(),
        None => (StatusCode::PAYLOAD_TOO_LARGE, "too large for a QR code").into_response(),
    }
}

/// GET /sub/:code/amnezia/:platform (i, a, w): the AmneziaVPN backup of the account («🇮🇷→🇩🇪 AWG» names inside)
async fn sub_amnezia(State(app): St, Path((code, platform)): Path<(String, String)>) -> Response {
    let u = match sub_user(&app, &code) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let Some(plat) = crate::amnezia::platform(&platform) else {
        return err(StatusCode::BAD_REQUEST, "platform: i, a or w");
    };
    let Some(body) = crate::amnezia::backup(&amnezia_configs(&app, &u).await, plat) else {
        return err(StatusCode::NOT_FOUND, "no config for AmneziaVPN");
    };
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!(
                    "attachment; filename=\"{}\"",
                    crate::amnezia::file_name(&u.username)
                ),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        body,
    )
        .into_response()
}

/// JSON for a `<script type="application/json">` block: `<`, `>`, `&` and the two JS line separators as
/// `\uXXXX`, so no value (a note, a server's name) can close the block or open a comment
pub(crate) fn script_json(v: &Value) -> String {
    let s = serde_json::to_string(v).unwrap_or_else(|_| "{}".into());
    let mut out = String::with_capacity(s.len() + 16);
    for c in s.chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(c),
        }
    }
    out
}

/// Fills `{{KEY}}` marks of a template in one pass (a filled-in value is never read for marks again)
pub(crate) fn fill(tpl: &str, vals: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(tpl.len() + 4096);
    let mut rest = tpl;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        match after.find("}}").map(|j| (&after[..j], j)) {
            Some((k, j)) if vals.iter().any(|(n, _)| *n == k) => {
                if let Some((_, v)) = vals.iter().find(|(n, _)| *n == k) {
                    out.push_str(v);
                }
                rest = &after[j + 2..];
            }
            _ => {
                out.push_str("{{");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A share link to read on a page without its secrets: `scheme://••••@host:port` (the part before `@`, the
/// query and the name are left out)
pub(crate) fn mask_uri(l: &str) -> String {
    let (scheme, rest) = l.split_once("://").unwrap_or(("link", l));
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let host = rest
        .rsplit_once('@')
        .map(|x| x.1)
        .unwrap_or(rest)
        .trim_end_matches('/');
    // a base64 body (vmess://…, ss without @) shows nothing of itself
    let host = if host.contains(':') && host.len() <= 80 {
        host
    } else {
        ""
    };
    if host.is_empty() {
        format!("{}://••••", scheme)
    } else {
        format!("{}://••••@{}", scheme, host)
    }
}

/// The data block of the page a browser gets (3.71): no link with a password (Hysteria2, Xray): the page fetches
/// one when its copy button is tapped.
pub(crate) fn web_only(data: &mut Value) {
    if let Some(list) = data["xray"].as_array_mut() {
        for x in list.iter_mut() {
            if let Some(o) = x.as_object_mut() {
                o.remove("link");
            }
        }
    }
    if let Some(list) = data["nodes"].as_array_mut() {
        for n in list.iter_mut() {
            if let Some(o) = n.as_object_mut() {
                o.remove("hy2");
            }
        }
    }
}

/// QR code of the combined subscription link (Hysteria2 + Xray) for v2rayNG / V2Box
async fn sub_v2_qr(State(app): St, Path(code): Path<String>) -> Response {
    let u = match sub_user(&app, &code) {
        Ok(u) => u,
        Err(r) => return r,
    };
    if !(u.has_proto("xray") || u.has_proto("hy2")) {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    match util::qr_svg(&v2_sub_link(&app, &u)) {
        Some(svg) => (
            [
                (header::CONTENT_TYPE, "image/svg+xml".to_string()),
                (header::CACHE_CONTROL, "no-store".to_string()),
            ],
            svg,
        )
            .into_response(),
        None => (StatusCode::PAYLOAD_TOO_LARGE, "too large for a QR code").into_response(),
    }
}

/// The user's i-th Xray link as text (the page's copy button; the link is not in the page itself)
async fn sub_xray_link(State(app): St, Path((code, i)): Path<(String, usize)>) -> Response {
    let u = match sub_user(&app, &code) {
        Ok(u) => u,
        Err(r) => return r,
    };
    match crate::xray::panel::user_links(&app, &u).into_iter().nth(i) {
        Some((_, l)) => (
            [
                (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            l,
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

/// QR code of the user's i-th Xray link
async fn sub_xray_qr(State(app): St, Path((code, i)): Path<(String, usize)>) -> Response {
    let u = match sub_user(&app, &code) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let Some((_, l)) = crate::xray::panel::user_links(&app, &u).into_iter().nth(i) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    match util::qr_svg(&l) {
        Some(svg) => (
            [
                (header::CONTENT_TYPE, "image/svg+xml".to_string()),
                (header::CACHE_CONTROL, "no-store".to_string()),
            ],
            svg,
        )
            .into_response(),
        None => (StatusCode::PAYLOAD_TOO_LARGE, "too large for a QR code").into_response(),
    }
}

async fn sub_json(State(app): St, Path(code): Path<String>, h: HeaderMap) -> Response {
    let u = match sub_user(&app, &code) {
        Ok(u) => u,
        Err(r) => return r,
    };
    crate::devices::note(&app, &u, &h);
    let sealed = crate::devices::wants_seal(&h);
    let mut data = sub_data(&app, &u);
    // 3.77: anything but the Kanki app gets no link with a secret
    if !sealed {
        web_only(&mut data);
    }
    crate::devices::reply(&h, &code, Json(data).into_response()).await
}

/// The user of a base64 subscription for other apps; the app is remembered among the user's devices
fn other_app(app: &App, code: &str, h: &HeaderMap) -> Result<User, Response> {
    let u = sub_user(app, code)?;
    crate::devices::note(app, &u, h);
    Ok(u)
}

/// The combined subscription the page offers for v2rayNG / V2Box: one Hysteria2 link per server (through
/// its tunnel when it has one, like the page shows) and every Xray link (base64)
async fn sub_v2(State(app): St, Path(code): Path<String>, h: HeaderMap) -> Response {
    let u = match other_app(&app, &code, &h) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let lines = v2_links(&app, &u);
    sub_lines_reply(&app, &u, lines)
}

/// The `subscription-userinfo` header value (V2Box, v2rayNG, Hiddify show the volume and the end date)
fn sub_userinfo(u: &User) -> String {
    let total = (u.limit_gb * 1_073_741_824.0) as i64;
    format!(
        "upload=0; download={}; total={}; expire={}",
        u.used_bytes.max(0),
        total,
        u.expires_at
    )
}

/// The `profile-title` header value: the panel's name and the account's, base64 so any language passes
fn sub_title(app: &App, u: &User) -> String {
    format!(
        "base64:{}",
        util::b64(format!("{} · {}", app.db.get("panel_name").trim(), u.username).as_bytes())
    )
}

/// The name of the status entry: what is left of the volume and of the days, as the app shows it on
/// every refresh ("∞" = no limit / no end date)
pub(crate) fn status_name(u: &User, now_ts: i64) -> String {
    let left = if u.limit_gb > 0.0 {
        format!("{:.2} GB", (u.limit_gb - u.used_gb()).max(0.0))
    } else {
        "∞".to_string()
    };
    let days = if u.expires_at > 0 {
        ((u.expires_at - now_ts).max(0) + 86399) / 86400
    } else {
        -1
    };
    let days = if days < 0 {
        "∞".to_string()
    } else {
        days.to_string()
    };
    let state = if u.active() {
        String::new()
    } else {
        format!("⛔ {} · ", u.status())
    };
    format!("{}📊 {} left · ⏳ {} days", state, left, days)
}

/// The status entry: a VLESS line to this device itself (127.0.0.1, port 1) that carries no traffic, only
/// its name with the live remaining volume and days, so the app shows them at the top of the list
pub(crate) fn status_line(u: &User, now_ts: i64) -> String {
    format!("vless://00000000-0000-0000-0000-000000000000@127.0.0.1:1?type=tcp&security=none&encryption=none#{}", pct(&status_name(u, now_ts)))
}

/// A base64 subscription of `lines` with the status entry first (accounts with Xray or Hysteria2) and the
/// headers the apps read
fn sub_lines_reply(app: &App, u: &User, mut lines: Vec<String>) -> Response {
    if u.has_proto("xray") || u.has_proto("hy2") {
        lines.insert(0, status_line(u, now()));
    }
    (
        [
            (
                header::HeaderName::from_static("subscription-userinfo"),
                sub_userinfo(u),
            ),
            (
                header::HeaderName::from_static("profile-title"),
                sub_title(app, u),
            ),
            (
                header::CONTENT_TYPE,
                "text/plain; charset=utf-8".to_string(),
            ),
        ],
        util::b64(lines.join("\n").as_bytes()),
    )
        .into_response()
}

/// Every Xray link of a user as a full Xray client config (a JSON array, which v2rayNG imports as profiles)
async fn sub_xray_json(State(app): St, Path(code): Path<String>, h: HeaderMap) -> Response {
    let u = match other_app(&app, &code, &h) {
        Ok(u) => u,
        Err(r) => return r,
    };
    match crate::xray::panel::user_client_configs(&app, &u) {
        Ok(v) => (
            [
                (
                    header::HeaderName::from_static("subscription-userinfo"),
                    sub_userinfo(&u),
                ),
                (
                    header::HeaderName::from_static("profile-title"),
                    sub_title(&app, &u),
                ),
            ],
            Json(v),
        )
            .into_response(),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "a link of this subscription could not be turned into a config",
        ),
    }
}

/// The links of the combined subscription: one Hysteria2 link per server (through its tunnel when it has one)
/// and every Xray link
pub(crate) fn v2_links(app: &App, u: &User) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    // an account that is not active (off, run out, over its data) gets no link
    if !u.active() {
        return lines;
    }
    for n in user_nodes(app, u) {
        let tw = crate::twin::of_node_core(app, &n, "hy2");
        let hy = if twin_protos(app, u, &n).contains(&"hysteria2") {
            hy2_link(app, u, &n, tw.as_ref())
        } else {
            None
        };
        lines.extend(hy.or_else(|| hy2_uri(app, u, &n)));
    }
    lines.extend(
        crate::xray::panel::user_links(app, u)
            .into_iter()
            .map(|x| x.1),
    );
    lines
}

/// The combined subscription link (Hysteria2 + Xray) that v2rayNG, Hiddify, NekoBox and V2Box keep up to date.
/// Hashed (3.65): the code itself never goes into a URL a proxy or CDN may log.
pub fn v2_sub_link(app: &App, u: &User) -> String {
    format!(
        "{}/sub/h/{}/v2",
        sub_origin(app),
        crate::sublink::hash_of(app, u)
    )
}

/// One subscription answer for an account found without its code in the URL: the same as
/// `/sub/<code>/<kind>`, never cached and never handed on as a referrer
async fn sub_kind(app: Arc<App>, u: User, kind: &str, h: HeaderMap) -> Response {
    let code = u.sub_code();
    let mut r = match kind {
        "" => sub_page(State(app), Path(code), h).await,
        "raw" => sub_raw(State(app), Path(code), h).await,
        "json" => sub_json(State(app), Path(code), h).await,
        "xray" => sub_xray(State(app), Path(code), h).await,
        "xjson" => sub_xray_json(State(app), Path(code), h).await,
        "v2" => sub_v2(State(app), Path(code), h).await,
        "v2qr" => sub_v2_qr(State(app), Path(code)).await,
        _ => return crate::devices::miss(),
    };
    let hd = r.headers_mut();
    hd.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    hd.insert(
        header::REFERRER_POLICY,
        header::HeaderValue::from_static("no-referrer"),
    );
    r
}

/// A V2Ray client (v2rayNG, V2Box, Hiddify, Streisand, NekoBox …) by its User-Agent: the one subscription link of an
/// account gives it the V2Ray subscription, a browser the account page
pub(crate) fn v2_client(h: &HeaderMap) -> bool {
    let ua = h
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    matches!(
        crate::devices::kind_of(ua).1,
        "v2rayNG"
            | "V2Box"
            | "Streisand"
            | "Shadowrocket"
            | "FoXray"
            | "NPV Tunnel"
            | "NekoBox"
            | "Hiddify"
            | "v2rayN"
            | "NekoRay"
            | "Happ"
            | "Karing"
    )
}

async fn sub_hashed(State(app): St, Path(hash): Path<String>, h: HeaderMap) -> Response {
    match crate::sublink::user_by_hash(&app, &hash) {
        Some(u) if v2_client(&h) && !crate::devices::wants_seal(&h) => {
            sub_kind(app, u, "v2", h).await
        }
        Some(u) => sub_kind(app, u, "", h).await,
        None => crate::devices::miss(),
    }
}

async fn sub_hashed_kind(
    State(app): St,
    Path((hash, kind)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    if !crate::sublink::KINDS.contains(&kind.as_str()) {
        return crate::devices::miss();
    }
    match crate::sublink::user_by_hash(&app, &hash) {
        Some(u) => sub_kind(app, u, &kind, h).await,
        None => crate::devices::miss(),
    }
}

/// The code in `X-Kanki-Sub` (or `Authorization: Bearer`): the account it names, or the miss answer
fn header_user(app: &App, h: &HeaderMap) -> Result<User, Response> {
    let code = crate::sublink::header_code(h).ok_or_else(crate::devices::miss)?;
    // 3.67.2: an app may send only the digits of the code (what a user typed); the page then names the full code
    if !code.contains('-') {
        return app
            .db
            .user_by_bare_code(&code)
            .ok_or_else(crate::devices::miss);
    }
    sub_user(app, &code)
}

async fn sub_header(State(app): St, h: HeaderMap) -> Response {
    match header_user(&app, &h) {
        Ok(u) => sub_kind(app, u, "", h).await,
        Err(r) => r,
    }
}

async fn sub_header_kind(State(app): St, Path(kind): Path<String>, h: HeaderMap) -> Response {
    if !crate::sublink::KINDS.contains(&kind.as_str()) {
        return crate::devices::miss();
    }
    match header_user(&app, &h) {
        Ok(u) => sub_kind(app, u, &kind, h).await,
        Err(r) => r,
    }
}

/// The subscription link first, then each Hysteria2 and Xray link, one per line: copied or saved as a file, it goes
/// into those apps at once (the subscription line keeps them up to date). None when the account has no such link.
pub fn links_text(app: &App, u: &User) -> Option<String> {
    let links = v2_links(app, u);
    if links.is_empty() {
        return None;
    }
    Some(format!("{}\n{}\n", v2_sub_link(app, u), links.join("\n")))
}

/// Subscription of only the user's Xray links (base64, for v2rayNG / V2Box)
async fn sub_xray(State(app): St, Path(code): Path<String>, h: HeaderMap) -> Response {
    let u = match other_app(&app, &code, &h) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let lines: Vec<String> = crate::xray::panel::user_links(&app, &u)
        .into_iter()
        .map(|x| x.1)
        .collect();
    sub_lines_reply(&app, &u, lines)
}

/// Every standard link of a user for other apps (Hysteria2 and WireGuard URIs, then Xray)
pub(crate) fn other_app_links(app: &App, u: &User) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    if !u.active() {
        return lines;
    }
    for n in user_nodes(app, u) {
        if let Some(h) = hy2_uri(app, u, &n) {
            lines.push(h);
        }
        // WireGuard only through a tunnel (see node_protos)
        if node_protos(app, u, &n).contains(&"wireguard") {
            if let Some(w) = wg_uri(app, u, &n, None) {
                lines.push(w);
            }
        }
        // the copies through the server's tunnel
        let tp = twin_protos(app, u, &n);
        if tp.contains(&"hysteria2") {
            lines.extend(hy2_link(
                app,
                u,
                &n,
                crate::twin::of_node_core(app, &n, "hy2").as_ref(),
            ));
        }
        if tp.contains(&"wireguard") {
            lines.extend(wg_uri(
                app,
                u,
                &n,
                crate::twin::of_node_core(app, &n, "wg").as_ref(),
            ));
        }
    }
    lines.extend(
        crate::xray::panel::user_links(app, u)
            .into_iter()
            .map(|x| x.1),
    );
    lines
}

/// Raw subscription for v2rayNG / Hiddify (Hysteria2 + WireGuard URIs, base64)
async fn sub_raw(State(app): St, Path(code): Path<String>, h: HeaderMap) -> Response {
    let u = match other_app(&app, &code, &h) {
        Ok(u) => u,
        Err(r) => return r,
    };
    // a V2Ray account: the same links as /v2 (Xray and Hysteria2), never a WireGuard link (3.58.1)
    let lines = if u.tier() == crate::access::Tier::Basic {
        v2_links(&app, &u)
    } else {
        other_app_links(&app, &u)
    };
    sub_lines_reply(&app, &u, lines)
}

/// The WireGuard link, to the server's endpoint or through its tunnel (`tw`)
fn wg_uri(app: &App, u: &User, n: &Node, tw: Option<&crate::twin::Twin>) -> Option<String> {
    if !u.active() || !u.has_proto("wg") || crate::cores::is_off(app, &n.id, "wg") {
        return None;
    }
    let info = node_info(n);
    let spub = info["wg_pub"]
        .as_str()
        .filter(|s| !s.is_empty())?
        .to_string();
    let port = info["wg_port"].as_str().unwrap_or("").to_string();
    let peer = app.db.ensure_peer(u.id, &n.id, "wg")?;
    let (addr, name) = match tw {
        Some(t) => (
            t.addr(t.port(app, port.parse().unwrap_or(0), false)),
            format!("{}-{}-tunnel", n.name, u.username),
        ),
        None => (
            host_port(&endpoint(app, n), &port),
            format!("{}-{}", n.name, u.username),
        ),
    };
    Some(format!(
        "wireguard://{}@{}?publickey={}&presharedkey={}&address={}&mtu={}#{}",
        pct(&peer.privkey),
        addr,
        pct(&spub),
        pct(&peer.psk),
        pct(&format!("{}/32", peer.ip)),
        crate::mtu::client(app, n, "wg", tw.is_some()),
        pct(&name)
    ))
}

async fn config_file_extra(
    st: St,
    Path((id, proto, extra)): Path<(i64, String, String)>,
    q: Query<HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    let code =
        q.0.get("sub")
            .cloned()
            .filter(|s| !s.is_empty())
            .or_else(|| crate::sublink::header_code(&h))
            .unwrap_or_default();
    let r = build_config(st, id, proto, q.0, &extra, Some(&h)).await;
    crate::devices::reply(&h, &code, r).await
}

async fn config_file(
    st: St,
    Path((id, proto)): Path<(i64, String)>,
    q: Query<HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    let code =
        q.0.get("sub")
            .cloned()
            .filter(|s| !s.is_empty())
            .or_else(|| crate::sublink::header_code(&h))
            .unwrap_or_default();
    let r = build_config(st, id, proto, q.0, "", Some(&h)).await;
    crate::devices::reply(&h, &code, r).await
}

fn text_conf(s: String) -> Response {
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; charset=utf-8".to_string(),
        )],
        s,
    )
        .into_response()
}

/// For the sales bot: the config of one protocol on one server -> (file name, text).
/// `tunnel`: the copy through the server's tunnel.
pub async fn bot_config(
    app: &Arc<App>,
    u: &User,
    n: &Node,
    proto: &str,
    tunnel: bool,
) -> Option<(String, String)> {
    let mut q: HashMap<String, String> = HashMap::new();
    q.insert("sub".to_string(), u.sub_code().to_string());
    q.insert(
        "node".to_string(),
        if tunnel {
            format!("{}{}", n.id, TUNNEL_SUFFIX)
        } else {
            n.id.clone()
        },
    );
    let resp = build_config(State(app.clone()), u.id, proto.to_string(), q, "", None).await;
    if resp.status() != StatusCode::OK {
        return None;
    }
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20).await.ok()?;
    let text = String::from_utf8(bytes.to_vec()).ok()?;
    Some((conf_file_name_via(app, u, n, proto, tunnel), text))
}

/// Every config of a user that AmneziaVPN can hold, as (name in the app, .conf text or Xray link), for its backup, in the
/// order the owner chose (3.34): AmneziaWG straight to each server, then AmneziaWG through the Iran tunnel, then WireGuard,
/// then the Xray links. 3.77: the names are short and visual: «🇩🇪 AWG» straight, «🇮🇷→🇩🇪 AWG» through Iran (WG, AWG, Xray).
pub async fn amnezia_configs(app: &Arc<App>, u: &User) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    // 3.78: the AmneziaVPN backup (AWG + WG + Xray) is PRO and VIP; a BASIC account has only the V2Ray link; an
    // account that is not active has none
    if u.tier() == crate::access::Tier::Basic || !u.active() {
        return out;
    }
    let nodes = user_nodes(app, u);
    // (protocol, its short name, only the configs through Iran / only the straight ones / both)
    for (proto, title, want) in [
        ("amneziawg", "AWG", Some(false)),
        ("amneziawg", "AWG", Some(true)),
        ("wireguard", "WG", None),
    ] {
        for n in &nodes {
            let cc = crate::exitgeo::cc(app, &n.id);
            for tunnel in [false, true] {
                let has = if tunnel {
                    twin_protos(app, u, n)
                } else {
                    node_protos(app, u, n)
                };
                if !has.contains(&proto) {
                    continue;
                }
                // a server reached only through Iran has no straight config: its own config goes with the tunnelled ones
                let via_iran = tunnel || crate::direct::through_tunnel(app, n);
                if want.is_some_and(|w| w != via_iran) {
                    continue;
                }
                if let Some((_, text)) = bot_config(app, u, n, proto, tunnel).await {
                    out.push((amnezia_name(via_iran, &cc, title), text));
                }
            }
        }
    }
    // then every Xray link the app can read (VLESS with Reality or TLS, VMess, Trojan, Shadowsocks); Hysteria2 it cannot
    for (link, cc, via) in crate::xray::panel::user_links_geo(app, u) {
        if crate::amnezia::server(&link, "Xray").is_none() {
            continue;
        }
        out.push((amnezia_name(via == "tunnel", &cc, "Xray"), link));
    }
    unique_names(out)
}

/// «🇩🇪 AWG» / «🇮🇷→🇩🇪 AWG»: the exit's flag (the Iran flag and an arrow first through the tunnel) and WG, AWG or Xray
pub fn amnezia_name(via_iran: bool, cc: &str, proto: &str) -> String {
    let to = crate::amnezia::flag(cc);
    let to = if to.is_empty() {
        "🌐".to_string()
    } else {
        to
    };
    if via_iran {
        format!("{}→{} {}", crate::amnezia::flag("IR"), to, proto)
    } else {
        format!("{} {}", to, proto)
    }
}

/// A name that repeats gets « 2», « 3» … (two Xray inbounds of one server stay apart in the app)
fn unique_names(list: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    list.into_iter()
        .map(|(name, v)| {
            let n = seen.entry(name.clone()).or_insert(0);
            *n += 1;
            (
                if *n == 1 {
                    name
                } else {
                    format!("{} {}", name, n)
                },
                v,
            )
        })
        .collect()
}

#[cfg(test)]
mod amnezia_name_tests {
    #[test]
    fn short_visual_names_show_the_route() {
        assert_eq!(super::amnezia_name(true, "DE", "AWG"), "🇮🇷→🇩🇪 AWG");
        assert_eq!(super::amnezia_name(true, "SE", "WG"), "🇮🇷→🇸🇪 WG");
        assert_eq!(super::amnezia_name(false, "de", "AWG"), "🇩🇪 AWG");
        assert_eq!(super::amnezia_name(false, "SE", "Xray"), "🇸🇪 Xray");
        assert_eq!(super::amnezia_name(true, "", "Xray"), "🇮🇷→🌐 Xray");
        let l = super::unique_names(vec![
            ("🇩🇪 Xray".into(), "a".into()),
            ("🇩🇪 Xray".into(), "b".into()),
            ("🇩🇪 AWG".into(), "c".into()),
        ]);
        assert_eq!(
            l.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
            vec!["🇩🇪 Xray", "🇩🇪 Xray 2", "🇩🇪 AWG"]
        );
    }
}

/// GET /api/users/:id/amnezia/:platform (i, a, w): the AmneziaVPN backup file of a user
async fn users_amnezia(
    State(app): St,
    h: HeaderMap,
    Path((id, platform)): Path<(i64, String)>,
) -> Response {
    guard!(app, h, "users:read");
    let Some(plat) = crate::amnezia::platform(&platform) else {
        return err(StatusCode::BAD_REQUEST, "platform: i, a or w");
    };
    let Some(u) = app.db.user(id) else {
        return err(StatusCode::NOT_FOUND, "user");
    };
    let Some(body) = crate::amnezia::backup(&amnezia_configs(&app, &u).await, plat) else {
        return err(
            StatusCode::NOT_FOUND,
            "this user has no WireGuard or AmneziaWG config",
        );
    };
    let name = crate::amnezia::file_name(&u.username);
    (
        [
            (
                header::CONTENT_TYPE,
                "application/json; charset=utf-8".to_string(),
            ),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", name),
            ),
        ],
        body,
    )
        .into_response()
}

/// `h`: the request of an app (its device is remembered); None = the panel's own bots
async fn build_config(
    State(app): St,
    id: i64,
    proto: String,
    q: HashMap<String, String>,
    extra: &str,
    h: Option<&HeaderMap>,
) -> Response {
    // the code in the link (`?sub=`), or (app 1.45) in `X-Kanki-Sub` so it is never in a URL; the account must be
    // the one of the path's id either way
    let sub = q
        .get("sub")
        .cloned()
        .filter(|s| !s.is_empty())
        .or_else(|| h.and_then(crate::sublink::header_code))
        .unwrap_or_default();
    let code = parse_code(&sub).map(|x| x.1).unwrap_or(sub);
    let Some(u) = app.db.user_by_code(id, &code) else {
        return crate::devices::miss();
    };
    if let Some(h) = h {
        crate::devices::note(&app, &u, h);
    }
    let node_id = q.get("node").cloned().unwrap_or_else(|| "local".into());
    // the second entry of a server: the same server, the link through the tunnel
    let (node_id, via_tunnel) = match node_id.strip_suffix(TUNNEL_SUFFIX) {
        Some(b) => (b.to_string(), true),
        None => (
            node_id,
            q.get("via").map(|v| v == "tunnel").unwrap_or(false),
        ),
    };
    // an account that is off, run out or over its data gets no config
    if !u.active() {
        return (StatusCode::FORBIDDEN, "account not active").into_response();
    }
    let Some(n) = app.db.node(&node_id).filter(|n| n.enabled) else {
        return (StatusCode::NOT_FOUND, "node").into_response();
    };
    if !app.db.serves(&u, &n, app.db.drain_keep(&n).as_ref()) {
        return (StatusCode::FORBIDDEN, "node not allowed").into_response();
    }
    let info = node_info(&n);
    let qr = |s: &str| -> Response {
        match util::qr_svg(s) {
            Some(svg) => {
                ([(header::CONTENT_TYPE, "image/svg+xml".to_string())], svg).into_response()
            }
            None => (StatusCode::PAYLOAD_TOO_LARGE, "too large for a QR code").into_response(),
        }
    };
    // the copy through the server's tunnel: its Iran address and the port that address carries here
    let core = match proto.as_str() {
        "wireguard" => "wg",
        "amneziawg" => "awg",
        "hysteria2" => "hy2",
        _ => return (StatusCode::NOT_FOUND, "proto").into_response(),
    };
    // a core switched off on this server gives no config
    if crate::cores::is_off(&app, &n.id, core) {
        return (
            StatusCode::NOT_FOUND,
            "protocol switched off on this server",
        )
            .into_response();
    }
    let tw = if via_tunnel {
        match crate::twin::of_node_core(&app, &n, core) {
            Some(t) => Some(t),
            None => return (StatusCode::NOT_FOUND, "this server has no tunnel").into_response(),
        }
    } else {
        None
    };
    if proto == "hysteria2" {
        if !u.has_proto("hy2") {
            return (StatusCode::FORBIDDEN, "protocol not allowed").into_response();
        }
        let Some(s) = hy2_link(&app, &u, &n, tw.as_ref()) else {
            return (StatusCode::NOT_FOUND, "Hysteria2 is not on this server").into_response();
        };
        return if extra == "qr" { qr(&s) } else { text_conf(s) };
    }
    let p = core;
    if !u.has_proto(p) {
        return (StatusCode::FORBIDDEN, "protocol not allowed").into_response();
    }
    // WireGuard goes only through a tunnel: straight to a server abroad its handshake does not pass in Iran
    if p == "wg" && tw.is_none() && !crate::direct::through_tunnel(&app, &n) {
        return (
            StatusCode::FORBIDDEN,
            "WireGuard goes only through a tunnel",
        )
            .into_response();
    }
    if p == "wg" && extra == "uri" {
        return match wg_uri(&app, &u, &n, tw.as_ref()) {
            Some(x) => text_conf(x),
            None => (
                StatusCode::NOT_FOUND,
                "protocol not installed on this server",
            )
                .into_response(),
        };
    }
    let spub = info[format!("{}_pub", p)]
        .as_str()
        .unwrap_or("")
        .to_string();
    let port = info[format!("{}_port", p)]
        .as_str()
        .unwrap_or("")
        .to_string();
    if spub.is_empty() {
        return (
            StatusCode::NOT_FOUND,
            "protocol not installed on this server",
        )
            .into_response();
    }
    let Some(peer) = app.db.ensure_peer(u.id, &n.id, p) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "keys").into_response();
    };
    let mut s = format!(
        "[Interface]\nPrivateKey = {}\nAddress = {}/32\nDNS = {}\nMTU = {}\n",
        peer.privkey,
        peer.ip,
        app.db.get("dns"),
        crate::mtu::client(&app, &n, p, tw.is_some())
    );
    if p == "awg" {
        let compat = app.db.on("awg_compat");
        let classic = ["Jc", "Jmin", "Jmax", "S1", "S2", "H1", "H2", "H3", "H4"];
        if let Some(arr) = info["awg"].as_array() {
            for kv in arr {
                if let (Some(k), Some(v)) = (kv[0].as_str(), kv[1].as_str()) {
                    if compat && !classic.contains(&k) {
                        continue;
                    }
                    s.push_str(&format!("{} = {}\n", k, v));
                }
            }
        }
    }
    let ep = match &tw {
        Some(t) => t.addr(t.port(&app, port.parse().unwrap_or(0), false)),
        None => host_port(&endpoint(&app, &n), &port),
    };
    s.push_str(&format!(
        "\n[Peer]\nPublicKey = {}\nPresharedKey = {}\nAllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = {}\nPersistentKeepalive = 25\n",
        spub, peer.psk, ep
    ));
    if extra == "qr" {
        return qr(&s);
    }
    if extra == "text" {
        return text_conf(s);
    }
    let fname = conf_file_name_via(&app, &u, &n, &proto, tw.is_some());
    (
        [
            (
                header::CONTENT_TYPE,
                "text/plain; charset=utf-8".to_string(),
            ),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", fname),
            ),
        ],
        s,
    )
        .into_response()
}

// ============================================================ Hysteria2 auth (local only, blocked at Caddy)

async fn hy2_auth(
    State(app): St,
    peer: axum::extract::ConnectInfo<std::net::SocketAddr>,
    uri: axum::http::Uri,
    h: HeaderMap,
    Json(b): Json<Value>,
) -> Response {
    // only the Hysteria server on this machine asks (http://127.0.0.1/…): not through Caddy (it adds an
    // X-Forwarded-For) and not from outside (old node installs listen on every address); otherwise
    // anyone could test subscription codes without a limit
    if !peer.0.ip().is_loopback() || h.contains_key("x-forwarded-for") {
        return Json(json!({ "ok": false })).into_response();
    }
    // and with the key only Hysteria's config on this machine has (3.65): another local program cannot
    // test codes either
    if !hy2_key_ok(
        crate::hy2::auth_key().as_deref(),
        crate::hy2::keyless_allowed(),
        uri.query(),
    ) {
        return Json(json!({ "ok": false })).into_response();
    }
    let auth = b["auth"].as_str().unwrap_or("").to_string();
    let name = crate::hy2::allowed_name(
        &app.hy2_allowed.lock().unwrap_or_else(|e| e.into_inner()),
        &auth,
    );
    if let Some(n) = name {
        if sync::conn_allowed(&app, &n).await {
            return Json(json!({ "ok": true, "id": n })).into_response();
        }
    }
    Json(json!({ "ok": false })).into_response()
}

/// The `k` of `/hy2/auth?k=…` against this machine's key. 3.68: no key file = no login (fail closed), except
/// where Kanki knowingly kept an older Hysteria without the key (`keyless`)
pub(crate) fn hy2_key_ok(want: Option<&str>, keyless: bool, query: Option<&str>) -> bool {
    let Some(want) = want else { return keyless };
    let got = query
        .unwrap_or("")
        .split('&')
        .find_map(|kv| kv.strip_prefix("k="))
        .unwrap_or("");
    !got.is_empty() && util::ct_eq(got, want)
}

// ============================================================ node agent

async fn agent_info(State(app): St) -> Response {
    Json(sync::local_info_async(&app).await).into_response()
}

async fn agent_sync(State(app): St, Json(req): Json<SyncReq>) -> Response {
    Json(sync::apply_local(&app, req).await).into_response()
}

async fn agent_repair(State(_): St) -> Response {
    Json(
        tokio::task::spawn_blocking(crate::admin::repair_services)
            .await
            .unwrap_or_else(|_| json!({"ok": false})),
    )
    .into_response()
}

async fn agent_ports(State(_): St, Json(b): Json<Value>) -> Response {
    Json(
        tokio::task::spawn_blocking(move || crate::admin::set_ports(&b))
            .await
            .unwrap_or_else(|_| json!({"ok": false})),
    )
    .into_response()
}

/// The panel deleted this node: everything the node runs is removed (just after this answer)
async fn agent_remove(State(_): St) -> Response {
    std::thread::spawn(crate::admin::remove_node);
    Json(json!({"ok": true})).into_response()
}

/// The panel asks this node to run the server agent too (tunnels, Xray on the same machine)
async fn agent_setup_tunnel(State(_): St, Json(b): Json<Value>) -> Response {
    let (panel, id, token) = (
        b["panel"].as_str().unwrap_or(""),
        b["id"].as_str().unwrap_or(""),
        b["token"].as_str().unwrap_or(""),
    );
    let insecure = b["insecure"].as_bool().unwrap_or(false);
    let r = tokio::task::spawn_blocking({
        let (p, i, t) = (panel.to_string(), id.to_string(), token.to_string());
        move || crate::admin::setup_tunnel_agent(&p, &i, &t, insecure)
    })
    .await
    .unwrap_or(Err("setup crashed".into()));
    match r {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => Json(json!({"ok": false, "error": e})).into_response(),
    }
}

async fn agent_update(State(app): St) -> Response {
    match crate::admin::self_update(&app).await {
        // (the tunnel agent of this machine, which runs the same file, was restarted by self_update)
        Ok(v) => Json(json!({"ok": true, "version": v})).into_response(),
        Err(e) => Json(json!({"ok": false, "error": e})).into_response(),
    }
}

#[cfg(test)]
mod panel_js_tests {
    #[test]
    fn the_panel_script_is_its_parts_in_order() {
        let js = super::PANEL_JS;
        assert!(js.starts_with("// Kanki Panel: the whole panel script."));
        // every page and the start code are in, in the order they depend on each other
        let at = |s: &str| js.find(s).unwrap_or_else(|| panic!("missing {}", s));
        assert!(
            at("function kuHead") < at("var FA={")
                && at("var FA={") < at("function t(k)")
                && at("function t(k)") < at("function pBot()")
        );
        assert!(
            at("function pBot()")
                < at(
                    "// ==================================================================== start"
                )
        );
        // a part that does not end with a new line would glue its last line to the next part's first one
        for p in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/panel/js")).unwrap()
        {
            let p = p.unwrap().path();
            let text = std::fs::read_to_string(&p).unwrap();
            assert!(
                text.ends_with('\n') || p.file_name().unwrap().to_string_lossy().starts_with("18-"),
                "{:?}",
                p
            );
        }
    }
}

#[cfg(test)]
mod account_page_tests {
    async fn body(r: axum::response::Response) -> String {
        String::from_utf8(
            axum::body::to_bytes(r.into_body(), 1 << 22)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap()
    }

    fn data_of(page: &str) -> serde_json::Value {
        let a = page
            .find("<script type=\"application/json\" id=\"data\">")
            .unwrap();
        let rest = &page[a..];
        let s = rest.find('>').unwrap() + 1;
        let e = rest.find("</script>").unwrap();
        let raw = &rest[s..e];
        assert!(
            !raw.contains('<') && !raw.contains('>') && !raw.contains('\u{2028}'),
            "{}",
            raw
        );
        serde_json::from_str(raw).unwrap()
    }

    /// 3.77: the browser's account page holds no secret in its markup or data, a value that closes the script block
    /// or holds a template mark cannot break out, its V2Ray links come one country at a time from `/v2c/<i>`, and the
    /// app's sealed page keeps what the Kanki app reads
    #[tokio::test]
    async fn the_account_page_leaks_no_secret_and_cannot_be_broken_out_of() {
        use tower::ServiceExt;
        let app = crate::test_app();
        let info = r#"{"hy2_port":"8443","wg_pub":"Zm9vYmFyYmF6cXV4cXV1eGZvb2JhcmJhenF1eHF1dXg=","wg_port":"51820"}"#;
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online) VALUES('local','</script><script>alert(1)</script><!-- {{DATA}} \u{2028}','https://127.0.0.1:9','198.51.100.7','t','custom',?1,1)", &[&info]).unwrap();
        app.db.set(
            "exit_geo",
            &serde_json::json!({ "local": { "ip": "198.51.100.7", "cc": "DE" } }).to_string(),
        );
        let u = app
            .db
            .create_user("hyuser", 10.0, 30, 1, "xray,hy2", "", "", 0)
            .unwrap();
        let n = app.db.node("local").unwrap();
        let link = super::hy2_link(&app, &u, &n, None).expect("a Hysteria2 link");
        let pass = link
            .split("://")
            .nth(1)
            .unwrap()
            .split('@')
            .next()
            .unwrap()
            .to_string();
        assert!(pass.len() >= 8);
        let web = body(super::sub_page_of(&app, &u, false)).await;
        assert!(
            !web.contains(&pass)
                && !web.contains("obfs-password=")
                && !web.contains("hysteria2://"),
            "the browser page carries a link"
        );
        // the server's address and name never reach the page
        assert!(!web.contains("198.51.100.7") && !web.contains("alert(1)"));
        // 3.79: the data, the same-origin effects script and the page's own script; nothing from elsewhere
        assert_eq!(
            web.matches("<script").count(),
            3,
            "only the page's own scripts"
        );
        assert!(
            web.contains("<script src=\"/assets/kanki-fx.js?v=")
                && !web.contains("<script src=\"http")
        );
        let d = data_of(&web);
        assert_eq!(
            (
                d["tier"].as_str(),
                d["v2"][0]["cc"].as_str(),
                d["v2"][0]["n"].as_i64(),
                d["v2"][0]["fa"].as_str()
            ),
            (Some("basic"), Some("DE"), Some(1), Some("آلمان"))
        );
        // 3.80: no core names in the page's data or markup; no Kanki app code or file for BASIC
        assert!(d["v2"][0].get("xray").is_none() && d["v2"][0].get("hy2").is_none());
        assert_eq!(
            (d["code"].as_str(), d["apk"].as_str()),
            (Some(""), Some(""))
        );
        // 3.78: a BASIC account's page has only the V2Ray fold
        assert_eq!(
            (
                d["sections"]["v2ray"].as_bool(),
                d["sections"]["amnezia"].as_bool(),
                d["sections"]["wg"].as_bool(),
                d["amnezia"].as_bool()
            ),
            (Some(true), Some(false), Some(false), Some(false))
        );
        assert!(
            d.get("nodes").is_none() && d.get("dns").is_none() && d.get("xray").is_none(),
            "no raw data dump: {}",
            d
        );
        assert!(
            d["link"].as_str().unwrap().contains("/sub/h/"),
            "the link to copy never holds the code"
        );
        // the page's «کپی» of the country fetches the real links
        let r = crate::api::master_router(app.clone())
            .oneshot(
                axum::http::Request::get(format!("/sub/{}/v2c/0", u.sub_code()))
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), axum::http::StatusCode::OK);
        assert_eq!(body(r).await, link);
        let r = crate::api::master_router(app.clone())
            .oneshot(
                axum::http::Request::get(format!("/sub/kanki-{}-0000000000/v2c/0", u.id))
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_ne!(
            r.status(),
            axum::http::StatusCode::OK,
            "a wrong code gets nothing"
        );
        // the Kanki app's sealed page keeps the link in its data block (the app reads it there)
        let app_page = body(super::sub_page_of(&app, &u, true)).await;
        assert!(app_page.contains("\"hy2\""));
        // 3.80: «کپی همه کانفیگ‌ها»: every link, plain URIs one a line (not JSON, not base64); a wrong code gets nothing
        let all = |code: String| {
            let app = app.clone();
            async move {
                let r = crate::api::master_router(app)
                    .oneshot(
                        axum::http::Request::get(format!("/sub/{}/v2all", code))
                            .body(axum::body::Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                (
                    r.status(),
                    r.headers()
                        .get("content-type")
                        .map(|v| v.to_str().unwrap_or("").to_string())
                        .unwrap_or_default(),
                    body(r).await,
                )
            }
        };
        let (st, ct, txt) = all(u.sub_code()).await;
        assert_eq!(
            (st, ct.as_str(), txt.as_str()),
            (
                axum::http::StatusCode::OK,
                "text/plain; charset=utf-8",
                link.as_str()
            )
        );
        assert_ne!(
            all(format!("kanki-{}-0000000000", u.id)).await.0,
            axum::http::StatusCode::OK
        );
        // a second server only for VIP: BASIC never gets its link, VIP gets both, each on its own line
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info,online,allowed_tiers) VALUES('vp','VIP SE','https://127.0.0.1:9','198.51.100.9','t','custom',?1,1,'vip')", &[&info]).unwrap();
        let mut geo = serde_json::json!({ "local": { "ip": "198.51.100.7", "cc": "DE" }, "vp": { "ip": "198.51.100.9", "cc": "SE" } });
        app.db.set("exit_geo", &geo.to_string());
        let (_, _, txt) = all(u.sub_code()).await;
        assert_eq!(
            txt.lines().count(),
            1,
            "BASIC: only its tier's server: {}",
            txt
        );
        assert!(!txt.contains("198.51.100.9"));
        let v = app
            .db
            .create_user("vipuser", 10.0, 30, 1, "xray,hy2,awg,wg,dns", "", "", 0)
            .unwrap();
        assert_eq!(v.tier(), crate::access::Tier::Vip);
        let (st, _, txt) = all(v.sub_code()).await;
        assert_eq!(st, axum::http::StatusCode::OK);
        let lines: Vec<&str> = txt.split('\n').collect();
        assert!(
            lines.len() >= 2
                && lines
                    .iter()
                    .all(|l| l.contains("://") && !l.trim().is_empty() && !l.contains('\r')),
            "{:?}",
            lines
        );
        assert!(txt.contains("198.51.100.9") && !txt.starts_with('{') && !txt.starts_with('['));
        assert!(
            lines.iter().all(|l| [
                "vless://",
                "vmess://",
                "trojan://",
                "ss://",
                "hysteria2://",
                "hy2://"
            ]
            .iter()
            .any(|p| l.starts_with(p))),
            "{:?}",
            lines
        );
        // 3.82: VIP's page: its activation code only (no V2Ray countries, no sublink tab); the same account from
        // before 3.82 keeps its countries in Persian, no core names in the markup's data
        let d = data_of(&body(super::sub_page_of(&app, &v, false)).await);
        assert_eq!(d["code"].as_str(), Some(v.sub_code().as_str()));
        assert!(
            d["v2"].as_array().unwrap().is_empty()
                && d["sections"]["v2ray"] == false
                && d["wg"].as_array().unwrap().is_empty(),
            "{}",
            d
        );
        app.db
            .exec("UPDATE users SET strict=0 WHERE id=?1", &[&v.id])
            .unwrap();
        let old = app.db.user(v.id).unwrap();
        let d = data_of(&body(super::sub_page_of(&app, &old, false)).await);
        assert_eq!(d["code"].as_str(), Some(v.sub_code().as_str()));
        assert!(
            d["v2"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["fa"] == "سوئد")
                && d["sections"]["v2ray"] == true
        );
        geo["vp"]["cc"] = serde_json::json!("NL");
        app.db.set("exit_geo", &geo.to_string());
    }

    #[test]
    fn template_marks_are_filled_once_and_links_are_masked() {
        let out = super::fill(
            "a{{X}}b{{Y}}c{{Z}}",
            &[("X", "{{Y}}".to_string()), ("Y", "2".to_string())],
        );
        assert_eq!(out, "a{{Y}}b2c{{Z}}");
        assert_eq!(
            super::mask_uri(
                "hysteria2://secret@de.example.net:8443/?obfs=salamander&obfs-password=x#DE"
            ),
            "hysteria2://••••@de.example.net:8443"
        );
        assert_eq!(
            super::mask_uri("vless://uuid@1.2.3.4:443?security=reality&pbk=k#n"),
            "vless://••••@1.2.3.4:443"
        );
        assert_eq!(
            super::mask_uri("vmess://eyJhZGQiOiIxLjIuMy40In0="),
            "vmess://••••"
        );
        assert_eq!(
            super::script_json(&serde_json::json!({"a": "</script>&\u{2029}"})),
            "{\"a\":\"\\u003c/script\\u003e\\u0026\\u2029\"}"
        );
    }

    /// A browser's account page and `/json` without the app's seal have no link with a secret; the WireGuard files
    /// carry readable names
    #[tokio::test]
    async fn the_browser_page_never_shows_app_only_protocols() {
        use tower::ServiceExt;
        let app = crate::test_app();
        let info = r#"{"wg_pub":"Zm9vYmFyYmF6cXV4cXV1eGZvb2JhcmJhenF1eHF1dXg=","wg_port":"51820","awg_pub":"Zm9vYmFyYmF6cXV4cXV1eGZvb2JhcmJhenF1eHF1dXg=","awg_port":"51821","hy2_port":"8443"}"#;
        app.db.exec("INSERT INTO nodes(id,name,address,endpoint,token,endpoint_mode,info) VALUES('n1','DE','https://127.0.0.1:9','198.51.100.7','t','custom',?1)", &[&info]).unwrap();
        app.db.set(
            "exit_geo",
            &serde_json::json!({ "n1": { "ip": "198.51.100.7", "cc": "SE" } }).to_string(),
        );
        let u = app
            .db
            .create_user("mixer", 10.0, 30, 1, "wg,awg,hy2", "", "", 0)
            .unwrap();
        app.db
            .exec("UPDATE users SET tier='vip' WHERE id=?1", &[&u.id])
            .unwrap();
        let u = app.db.user(u.id).unwrap();
        // 3.82: a strict VIP account's page lists no file at all (the app only); one from before keeps its files
        assert!(crate::api::web_data(&app, &u)["wg"]
            .as_array()
            .unwrap()
            .is_empty());
        app.db
            .exec("UPDATE users SET strict=0 WHERE id=?1", &[&u.id])
            .unwrap();
        let u = app.db.user(u.id).unwrap();
        let web = body(super::sub_page_of(&app, &u, false)).await;
        assert!(
            !web.contains("\"dns\"") && !web.contains("hysteria2://"),
            "browser page leaks an app-only protocol or a secret link"
        );
        let d = data_of(&web);
        let files: Vec<&str> = d["wg"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["file"].as_str().unwrap())
            .collect();
        // AmneziaWG straight to the server (a browser gets no direct WireGuard): the country, never the address
        assert_eq!(files, vec!["Sweden.conf"]);
        assert!(d["amnezia"].as_bool().unwrap());
        // `/json` without the app's seal: no Hysteria2 link with its password, and Kanki DNS is gone for everyone
        let r = crate::api::master_router(app.clone())
            .oneshot(
                axum::http::Request::get(format!("/sub/{}/json", u.sub_code()))
                    .header("user-agent", "Mozilla/5.0")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let j: serde_json::Value = serde_json::from_str(&body(r).await).unwrap();
        assert!(j.get("dns").is_none(), "{}", j);
        for n in j["nodes"].as_array().unwrap() {
            assert!(n.get("hy2").is_none(), "{}", n);
        }
        let mut only = serde_json::json!({ "nodes": [{ "id": "b", "protocols": ["hysteria2"], "hy2": "hysteria2://secret@x:1" }], "xray": [{ "link": "vless://s@x:1" }] });
        super::web_only(&mut only);
        assert_eq!(
            only,
            serde_json::json!({ "nodes": [{ "id": "b", "protocols": ["hysteria2"] }], "xray": [{}] })
        );
    }

    /// The one subscription link (`/sub/h/<hash>`): a V2Ray client gets the V2Ray subscription with the volume
    /// header, a browser the account page
    #[tokio::test]
    async fn the_one_link_serves_v2ray_clients_and_browsers() {
        use tower::ServiceExt;
        let app = crate::test_app();
        let u = app
            .db
            .create_user("one1", 10.0, 30, 2, "xray,hy2", "", "", 0)
            .unwrap();
        let path = format!("/sub/h/{}", crate::sublink::hash_of(&app, &u));
        let get = |ua: &'static str| {
            let (app, path) = (app.clone(), path.clone());
            async move {
                crate::api::master_router(app)
                    .oneshot(
                        axum::http::Request::get(path)
                            .header("user-agent", ua)
                            .body(axum::body::Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap()
            }
        };
        let r = get("v2rayNG/1.9.30").await;
        assert_eq!(r.status(), axum::http::StatusCode::OK);
        let info = r.headers()["subscription-userinfo"]
            .to_str()
            .unwrap()
            .to_string();
        assert!(
            info.contains("total=10737418240")
                && info.contains(&format!("expire={}", u.expires_at)),
            "{}",
            info
        );
        assert!(!body(r).await.contains("<html"));
        let r = get("Mozilla/5.0 (Linux; Android 14)").await;
        assert!(r.headers().get("subscription-userinfo").is_none());
        assert!(body(r).await.contains("KANKI VPN"));
    }

    /// The QR of the V2Ray subscription link: only for accounts with Xray or Hysteria2, only with a real code
    #[tokio::test]
    async fn the_v2_qr_is_only_for_v2ray_accounts() {
        use tower::ServiceExt;
        let app = crate::test_app();
        let v = app
            .db
            .create_user("vq", 10.0, 30, 1, "xray,hy2", "", "", 0)
            .unwrap();
        let g = app
            .db
            .create_user("gq", 10.0, 30, 1, "wg", "", "", 0)
            .unwrap();
        let get = |uri: String| {
            let app = app.clone();
            async move {
                crate::api::master_router(app)
                    .oneshot(
                        axum::http::Request::get(uri)
                            .body(axum::body::Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap()
            }
        };
        let r = get(format!("/sub/{}/v2qr", v.sub_code())).await;
        assert_eq!(r.status(), axum::http::StatusCode::OK);
        assert_eq!(r.headers()["content-type"], "image/svg+xml");
        assert_eq!(
            get(format!("/sub/{}/v2qr", g.sub_code())).await.status(),
            axum::http::StatusCode::NOT_FOUND
        );
        assert_ne!(
            get(format!("/sub/kanki-{}-{}/v2qr", v.id, g.code))
                .await
                .status(),
            axum::http::StatusCode::OK
        );
    }
}

#[cfg(test)]
mod users_page_tests {
    /// 3.77: one «Users» list for every core that opens on «Online» (then Offline, Expired, All), no separate Xray
    /// users list, and the free trials on their own page of the same section
    #[test]
    fn one_users_list_opens_on_online_and_trials_live_apart() {
        let js = super::PANEL_JS;
        // 3.79: three compact one-line pills in one row (Online first, then All and Expired; no Offline tab), CSS dots
        assert!(
            js.contains("S.filter=['online','all','finished'].indexOf(S.goF)>=0?S.goF:'online'")
        );
        assert!(js.contains("var c=[['g',on,'Online','online'],['',n,'All','all'],['y',exp,'Expired','finished']];") && js.contains("<i class=\"ufd "));
        assert!(!js.contains("'Offline','offline']"));
        assert!(
            !js.contains("'Xray users','xray'")
                && !js.contains("['users','Xray users']")
                && !js.contains("function xrUsersTab")
        );
        assert!(js.contains("['users','Users','users',[['users','','Users'],['trials','','Trials'],['plans','','Plans']],'Users']") && js.contains("window.p_trials=p_trials") && js.contains("window.p_plans=p_plans"));
        // the router knows both pages (a page it does not know opens the dashboard)
        assert!(js.contains("['trials','Trials','users'],['plans','Plans','bot']"));
        assert!(
            js.contains("api('GET','/api/trials')")
                && js.contains("api('DELETE','/api/trials/'+id)")
        );
    }
}

#[cfg(test)]
mod media_tests {
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    async fn get(
        app: &std::sync::Arc<crate::App>,
        path: &str,
        hs: &[(&str, &str)],
    ) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let mut r = Request::get(path);
        for (k, v) in hs {
            r = r.header(*k, *v);
        }
        let res = super::master_router(app.clone())
            .oneshot(r.body(axum::body::Body::empty()).unwrap())
            .await
            .unwrap();
        let (parts, body) = res.into_parts();
        (
            parts.status,
            parts.headers,
            axum::body::to_bytes(body, 4 << 20).await.unwrap().to_vec(),
        )
    }

    const LOGO: &[u8] = include_bytes!("../../assets/sub/kanki-logo.webp");
    const MUSIC: &[u8] = include_bytes!("../../assets/audio/kanki-ambient.mp3");

    /// The width and height in a WebP's first chunk (lossy VP8, lossless VP8L or extended VP8X)
    fn webp_size(f: &[u8]) -> Option<(u32, u32)> {
        let le = |b: &[u8]| b.iter().rev().fold(0u32, |a, x| (a << 8) | *x as u32);
        match f.get(12..16)? {
            b"VP8 " => Some((le(f.get(26..28)?) & 0x3fff, le(f.get(28..30)?) & 0x3fff)),
            b"VP8L" => {
                let b = le(f.get(21..25)?);
                Some(((b & 0x3fff) + 1, ((b >> 14) & 0x3fff) + 1))
            }
            b"VP8X" => Some((le(f.get(24..27)?) + 1, le(f.get(27..30)?) + 1)),
            _ => None,
        }
    }

    /// 3.79: the logo loop, its poster and the ambient music come out of the binary whole (200) or by one byte range
    /// (206, as Safari asks for a video), with their type, `Accept-Ranges` and a week of immutable cache; a range past
    /// the end or backwards is 416, several ranges or another unit get the whole file; the files stay in their budget
    #[tokio::test]
    async fn the_media_are_served_whole_or_by_range_with_a_week_of_cache() {
        let app = crate::test_app();
        for (path, ctype, file) in [
            ("/assets/kanki-logo.webp", "image/webp", LOGO),
            ("/assets/kanki-ambient.mp3", "audio/mpeg", MUSIC),
        ] {
            let n = file.len();
            let (st, h, b) = get(&app, path, &[]).await;
            assert_eq!(st, StatusCode::OK, "{}", path);
            assert_eq!(
                (
                    h["content-type"].to_str().unwrap(),
                    h["accept-ranges"].to_str().unwrap()
                ),
                (ctype, "bytes"),
                "{}",
                path
            );
            assert_eq!(h["cache-control"], "public, max-age=604800, immutable");
            assert_eq!(b, file, "{}", path);
            let (st, h, b) = get(&app, path, &[("range", "bytes=0-99")]).await;
            assert_eq!(
                (st, h["content-range"].to_str().unwrap(), b.as_slice()),
                (
                    StatusCode::PARTIAL_CONTENT,
                    format!("bytes 0-99/{}", n).as_str(),
                    &file[..100]
                )
            );
            let (st, h, b) = get(&app, path, &[("range", "bytes=-10")]).await;
            assert_eq!(
                (st, h["content-range"].to_str().unwrap(), b.as_slice()),
                (
                    StatusCode::PARTIAL_CONTENT,
                    format!("bytes {}-{}/{}", n - 10, n - 1, n).as_str(),
                    &file[n - 10..]
                )
            );
            let (st, _, b) = get(&app, path, &[("range", &format!("bytes={}-", n - 1))]).await;
            assert_eq!(
                (st, b.as_slice()),
                (StatusCode::PARTIAL_CONTENT, &file[n - 1..])
            );
            let (st, _, b) =
                get(&app, path, &[("range", &format!("bytes=100-{}", n + 5000))]).await;
            assert_eq!(
                (st, b.len()),
                (StatusCode::PARTIAL_CONTENT, n - 100),
                "an end past the file is cut to it"
            );
            for bad in [
                format!("bytes={}-", n),
                "bytes=5-2".to_string(),
                "bytes=-0".to_string(),
                "bytes=99999999999999999999-".to_string(),
                "bytes=a-b".to_string(),
            ] {
                let (st, h, b) = get(&app, path, &[("range", &bad)]).await;
                assert_eq!(
                    (st, h["content-range"].to_str().unwrap(), b.len()),
                    (
                        StatusCode::RANGE_NOT_SATISFIABLE,
                        format!("bytes */{}", n).as_str(),
                        0
                    ),
                    "{} {}",
                    path,
                    bad
                );
            }
            for whole in ["bytes=0-1,5-6", "items=0-1"] {
                let (st, _, b) = get(&app, path, &[("range", whole)]).await;
                assert_eq!((st, b.len()), (StatusCode::OK, n), "{} {}", path, whole);
            }
        }
        // the budget: a 256 px static emblem (<= 40 KB), a 57 s loop of music
        assert!(
            LOGO.len() <= 40 * 1024 && MUSIC.len() <= 600 * 1024,
            "{} {}",
            LOGO.len(),
            MUSIC.len()
        );
        // a WebP of 256 x 256 (VP8 / VP8L / VP8X header), an MP3
        assert!(&LOGO[..4] == b"RIFF" && &LOGO[8..12] == b"WEBP");
        let (w, h) = webp_size(LOGO).expect("a readable WebP header");
        assert_eq!((w, h), (256, 256));
        // the old video loop and its poster are gone from the binary and from the router
        for gone in ["/assets/kanki-logo.mp4", "/assets/kanki-logo-poster.webp"] {
            let (st, _, _) = get(&app, gone, &[]).await;
            assert_ne!(st, StatusCode::OK, "{}", gone);
        }
        assert!(&MUSIC[..3] == b"ID3" || (MUSIC[0] == 0xFF && MUSIC[1] & 0xE0 == 0xE0));
        // the shared effects script, gzipped for a browser that takes it
        let (st, h, _) = get(&app, "/assets/kanki-fx.js", &[("accept-encoding", "gzip")]).await;
        assert_eq!(
            (
                st,
                h["content-type"].to_str().unwrap(),
                h["content-encoding"].to_str().unwrap()
            ),
            (
                StatusCode::OK,
                "application/javascript; charset=utf-8",
                "gzip"
            )
        );
    }

    /// 3.79: the mini app and the browser's account page are sent with a CSP that lets in their own media (the logo
    /// loop, its poster, the music) and images and nothing from elsewhere; both say «KANKI VPN», never «KANKI PING»
    #[tokio::test]
    async fn the_pages_take_their_own_media_and_say_kanki_vpn() {
        let app = crate::test_app();
        for csp in [super::SUB_CSP, crate::miniapp::MINIAPP_CSP] {
            assert!(
                csp.contains("media-src 'self'")
                    && csp.contains("img-src 'self'")
                    && csp.contains("default-src 'self'")
                    && csp.contains("object-src 'none'"),
                "{}",
                csp
            );
            assert!(!csp.contains('*') && !csp.contains("http:"), "{}", csp);
        }
        let (st, h, b) = get(&app, "/tg/", &[]).await;
        assert_eq!(
            (st, h["content-security-policy"].to_str().unwrap()),
            (StatusCode::OK, crate::miniapp::MINIAPP_CSP)
        );
        let mini = String::from_utf8(b).unwrap();
        assert!(
            mini.contains("KANKI <span>VPN</span>")
                && mini.contains(&format!("/assets/kanki-fx.js?v={}", crate::VERSION))
                && mini.contains("<img src=\"/assets/kanki-logo.webp\"")
        );
        let u = app
            .db
            .create_user("vpn1", 10.0, 30, 1, "xray,hy2", "", "", 0)
            .unwrap();
        let path = format!("/sub/h/{}", crate::sublink::hash_of(&app, &u));
        let (st, h, b) = get(
            &app,
            &path,
            &[("user-agent", "Mozilla/5.0 (Linux; Android 14)")],
        )
        .await;
        assert_eq!(
            (st, h["content-security-policy"].to_str().unwrap()),
            (StatusCode::OK, super::SUB_CSP)
        );
        let page = String::from_utf8(b).unwrap();
        assert!(
            page.contains("<img src=\"/assets/kanki-logo.webp\"")
                && page.contains(&format!("/assets/kanki-fx.js?v={}", crate::VERSION))
                && !page.contains("{{V}}")
        );
        for (name, html) in [
            ("miniapp", mini.as_str()),
            ("sub", page.as_str()),
            (
                "miniapp.html",
                include_str!("../../assets/bot/miniapp.html"),
            ),
            ("sub.html", include_str!("../../assets/sub/sub.html")),
        ] {
            assert!(
                !html.to_ascii_uppercase().contains("KANKI PING") && html.contains("KANKI"),
                "{}",
                name
            );
            // 3.80: the static emblem only — no video loop, no poster, no coloured balls anywhere
            assert!(
                !html.contains("kanki-logo.mp4")
                    && !html.contains("kanki-logo-poster")
                    && !html.contains("<video"),
                "{}",
                name
            );
            for ball in ["🔵", "🟣", "🟡"] {
                assert!(!html.contains(ball), "{} {}", name, ball);
            }
        }
        // 3.80: the browser page's own copy never names a core (the template; its data is checked in the sub tests)
        let tpl = include_str!("../../assets/sub/sub.html");
        for bad in ["Xray", "Hysteria2", "AWG", "github.com"] {
            assert!(!tpl.contains(bad), "sub.html says {}", bad);
        }
        // the copy-all button fetches the plain list; every download goes through /dl/ or an official store
        assert!(
            tpl.contains("'/sub/'+SUB+'/v2all'")
                && tpl.contains("/dl/v2rayn-win")
                && tpl.contains("/dl/v2rayng-apk")
                && tpl.contains("/dl/amnezia-win")
                && tpl.contains("/dl/amnezia-apk")
        );
        let mini_tpl = include_str!("../../assets/bot/miniapp.html");
        assert!(
            mini_tpl.contains("['sub','اشتراک من','shield']")
                && !mini_tpl.contains("github.com/2dust")
                && !mini_tpl.contains("github.com/amnezia")
        );
    }
}
