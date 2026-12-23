//! One link for every app (4.3): the account's configs in the form the app that asks reads. The app is known by its name
//! (User-Agent), or the link says the form itself (`?format=clash`); a browser gets the account's page.
//!
//! Every form is made from the same list (`entries`), so no app gets a server another one does not, except what it cannot
//! run at all: that is left out of its config, never handed over broken.
mod clash;
mod singbox;
mod tunnel;
mod zip;

pub use tunnel::WgConf;

use crate::access::Tier;
use crate::db::User;
use crate::util::{self, now};
use crate::xray::panel::{read_link, Link};
use crate::App;
use axum::http::{header, HeaderName, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::Value;
use std::collections::HashMap;

/// What an app opens to see which server is the quickest
const TEST_URL: &str = "https://www.gstatic.com/generate_204";
/// The networks of a home or an office: opened straight, never through the VPN
const HOME_NETS: &[&str] = &[
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "224.0.0.0/4",
    "::1/128",
    "fc00::/7",
    "fe80::/10",
];
/// How often an app reads its subscription again (hours), unless the setting `sub_hours` says otherwise
const HOURS: u32 = 12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    /// the account's page
    Page,
    /// one link a line, in base64: every V2Ray app
    Links,
    /// … and as they are
    Plain,
    /// mihomo's YAML
    Clash,
    SingBox(singbox::Version),
    /// whole Xray configs
    Xray,
    /// WireGuard's files, AmneziaWG's files (one as it is, more in a zip)
    WireGuard,
    AmneziaWg,
}

impl Format {
    /// `?format=…` (None = no such form)
    pub fn named(s: &str) -> Option<Format> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "page" | "html" => Format::Page,
            "links" | "base64" | "v2ray" | "sub" => Format::Links,
            "plain" | "raw" | "text" => Format::Plain,
            "clash" | "mihomo" | "meta" | "yaml" => Format::Clash,
            "singbox" | "sing-box" => Format::SingBox(singbox::NEWEST),
            "xray" | "json" => Format::Xray,
            "wireguard" | "wg" => Format::WireGuard,
            "amneziawg" | "awg" => Format::AmneziaWg,
            _ => return None,
        })
    }

    /// The form an app reads, by its name. Hiddify calls itself all of them at once and is best with links.
    pub fn of_app(ua: &str) -> Format {
        let l = ua.to_ascii_lowercase();
        let has = |k: &[&str]| k.iter().any(|x| l.contains(x));
        if has(&["hiddify", "nekobox", "nekoray", "karing", "happ/", "v2ray"]) {
            Format::Links
        } else if has(&["clash", "mihomo", "stash/", "verge"]) {
            Format::Clash
        } else if has(&["sing-box", "singbox", "sfa/", "sfi/", "sfm/", "sft/"]) {
            Format::SingBox(singbox::version_of(ua))
        } else {
            Format::Links
        }
    }
}

/// One config of an account, whatever app it goes to
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
}

#[derive(Clone, Debug)]
pub enum Kind {
    Link(Link),
    Wg(WgConf),
}

/// Names no two entries share: a second «DE» is «DE 2»
fn unique(list: &mut [Entry]) {
    let mut seen: HashMap<String, usize> = HashMap::new();
    for e in list {
        let n = seen.entry(e.name.clone()).or_insert(0);
        *n += 1;
        if *n > 1 {
            e.name = format!("{} {}", e.name, n);
        }
    }
}

/// The WireGuard and AmneziaWG configs of an account: (name, config), AmneziaWG first, straight ones first. An account that
/// was sold V2Ray alone has none (3.58.1), and WireGuard is there only through Iran.
fn tunnels(app: &App, u: &User) -> Vec<Entry> {
    let mut out = vec![];
    if u.tier() == Tier::Basic || !u.active() {
        return out;
    }
    for (proto, title) in [("amneziawg", "AWG"), ("wireguard", "WG")] {
        for n in crate::api::user_nodes(app, u) {
            for tunnel in [false, true] {
                let has = if tunnel {
                    crate::api::twin_protos(app, u, &n)
                } else {
                    crate::api::node_protos(app, u, &n)
                };
                if !has.contains(&proto) {
                    continue;
                }
                let awg = proto == "amneziawg";
                let core = if awg { "awg" } else { "wg" };
                let tw = if tunnel {
                    crate::twin::of_node_core(app, &n, core)
                } else {
                    None
                };
                match WgConf::of(app, u, &n, awg, tw.as_ref()) {
                    Ok(c) => {
                        let iran = tunnel || crate::direct::through_tunnel(app, &n);
                        let cc = crate::exitgeo::cc(app, &n.id);
                        out.push(Entry {
                            name: crate::api::amnezia_name(iran, &cc, title),
                            kind: Kind::Wg(c),
                        });
                    }
                    Err((_, why)) => eprintln!(
                        "subscription: {} of user {} on {}: {}",
                        proto, u.id, n.id, why
                    ),
                }
            }
        }
    }
    unique(&mut out);
    out
}

/// Every config of an account: the V2Ray links in their order, then the tunnels
fn entries(app: &App, u: &User) -> Vec<Entry> {
    let mut out = vec![];
    for l in crate::api::v2_links(app, u) {
        match read_link(&l) {
            Ok(l) => out.push(Entry {
                name: if l.name.is_empty() {
                    l.scheme.to_uppercase()
                } else {
                    l.name.clone()
                },
                kind: Kind::Link(l),
            }),
            // (never the link itself: it has a password in it)
            Err(e) => eprintln!("subscription: a link of user {}: {}", u.id, e),
        }
    }
    out.extend(tunnels(app, u));
    unique(&mut out);
    out
}

/// Every Xray link of an account as a full client config, in the order of the subscription
fn xray_configs(app: &App, u: &User) -> Result<Vec<Value>, String> {
    crate::api::xray_confs(app, u)
        .iter()
        .map(|c| crate::xray::panel::client_config(app, &c.name, &c.link))
        .collect()
}

/// The links of every V2Ray app: Xray, Hysteria2, then WireGuard beside them for an account that has it
pub fn links(app: &App, u: &User) -> Vec<String> {
    let mut l = crate::api::v2_links(app, u);
    l.extend(tunnels(app, u).into_iter().filter_map(|e| match e.kind {
        Kind::Wg(c) if !c.awg => Some(c.uri(&e.name)),
        _ => None,
    }));
    l
}

/// Apps that show what is left themselves (`Subscription-Userinfo`) and pick the quickest server on their own: an entry that
/// is no server is only in their way
fn shows_usage(ua: &str) -> bool {
    let l = ua.to_ascii_lowercase();
    ["hiddify", "happ/", "karing", "nekobox", "shadowrocket"]
        .iter()
        .any(|x| l.contains(x))
}

/// `Support-Url`: a Telegram address of the panel's settings as a link
fn support_url(app: &App) -> Option<String> {
    let s = app.db.get("support");
    let s = s.trim();
    let name = |n: &str| {
        n.len() >= 4
            && n.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'+' || c == b'-')
    };
    if let Some(n) = s.strip_prefix('@').filter(|n| name(n)) {
        return Some(format!("https://t.me/{}", n));
    }
    s.strip_prefix("https://t.me/")
        .filter(|n| name(n))
        .map(|_| s.to_string())
}

/// What every answer to an app says of the account besides its configs, by the names all of them read
fn about(app: &App, u: &User, file: &str) -> Vec<(HeaderName, String)> {
    let h = HeaderName::from_static;
    let hours = app
        .db
        .get("sub_hours")
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|n| (1..=168).contains(n))
        .unwrap_or(HOURS);
    let mut v = vec![
        (h("subscription-userinfo"), crate::api::sub_userinfo(u)),
        (h("profile-title"), crate::api::sub_title(app, u)),
        (h("profile-update-interval"), hours.to_string()),
        (header::CACHE_CONTROL, "no-store".to_string()),
        (header::REFERRER_POLICY, "no-referrer".to_string()),
    ];
    v.extend(support_url(app).map(|s| (h("support-url"), s)));
    // (an account of the Kanki app alone has no page)
    if u.shows_v2() || u.shows_wg() {
        v.push((h("profile-web-page-url"), crate::api::account_link(app, u)));
    }
    if !file.is_empty() {
        v.push((
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}\"", file),
        ));
    }
    v
}

fn answer(mut head: Vec<(HeaderName, String)>, kind: &str, body: impl IntoResponse) -> Response {
    head.push((header::CONTENT_TYPE, kind.to_string()));
    let mut r = body.into_response();
    for (k, v) in head {
        match axum::http::HeaderValue::from_str(&v) {
            Ok(v) => {
                r.headers_mut().insert(k, v);
            }
            Err(e) => eprintln!("subscription: header {}: {}", k, e),
        }
    }
    r
}

const TEXT: &str = "text/plain; charset=utf-8";

/// `lines` as a subscription for the app `ua`: base64 (`plain`: as they are), with what is left as its first entry
pub fn lines_reply(app: &App, u: &User, mut lines: Vec<String>, ua: &str, plain: bool) -> Response {
    let wanted = app.db.get("sub_info") != "0" && !shows_usage(ua);
    if wanted && !plain && (!lines.is_empty() || !u.active()) {
        lines.insert(0, crate::api::status_line(u, now()));
    }
    let text = lines.join("\n");
    let body = if plain {
        text
    } else {
        util::b64(text.as_bytes())
    };
    answer(about(app, u, ""), TEXT, body)
}

/// The account's configs in form `f` for the app `ua`
pub fn reply(app: &App, u: &User, f: Format, ua: &str) -> Response {
    let file = |end: &str| format!("KANKI-{}{}", u.username, end);
    match f {
        Format::Page | Format::Links => lines_reply(app, u, links(app, u), ua, false),
        Format::Plain => lines_reply(app, u, links(app, u), ua, true),
        Format::Clash => {
            let off = if u.active() { "" } else { u.status() };
            answer(
                about(app, u, &file(".yaml")),
                "text/yaml; charset=utf-8",
                clash::config(&entries(app, u), off),
            )
        }
        Format::SingBox(v) => answer(
            about(app, u, ""),
            "application/json; charset=utf-8",
            singbox::config(&entries(app, u), v).to_string(),
        ),
        Format::Xray => match xray_configs(app, u) {
            Ok(v) => answer(
                about(app, u, ""),
                "application/json; charset=utf-8",
                Json(v),
            ),
            Err(e) => {
                eprintln!("subscription: the Xray configs of user {}: {}", u.id, e);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "a link of this subscription could not be turned into a config",
                )
                    .into_response()
            }
        },
        Format::WireGuard | Format::AmneziaWg => {
            let awg = f == Format::AmneziaWg;
            let files: Vec<(String, String)> = files(app, u, awg);
            match files.as_slice() {
                [] => (StatusCode::NOT_FOUND, "no such config").into_response(),
                [(name, text)] => answer(about(app, u, name), TEXT, text.clone()),
                many => answer(
                    about(app, u, &file(if awg { "-awg.zip" } else { "-wg.zip" })),
                    "application/zip",
                    zip::pack(many),
                ),
            }
        }
    }
}

/// The .conf files of one kind: (file name, text). The names are the ones of the page and the bots.
fn files(app: &App, u: &User, awg: bool) -> Vec<(String, String)> {
    let proto = if awg { "amneziawg" } else { "wireguard" };
    let core = if awg { "awg" } else { "wg" };
    let mut out = vec![];
    if u.tier() == Tier::Basic || !u.active() {
        return out;
    }
    for n in crate::api::user_nodes(app, u) {
        for tunnel in [false, true] {
            let (has, tw) = if tunnel {
                (
                    crate::api::twin_protos(app, u, &n),
                    crate::twin::of_node_core(app, &n, core),
                )
            } else {
                (crate::api::node_protos(app, u, &n), None)
            };
            if !has.contains(&proto) {
                continue;
            }
            if let Ok(c) = WgConf::of(app, u, &n, awg, tw.as_ref()) {
                out.push((
                    crate::api::conf_file_name_via(app, u, &n, proto, tunnel),
                    c.text(),
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
