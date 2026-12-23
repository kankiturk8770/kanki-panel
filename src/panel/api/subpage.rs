//! The account's page and what it shows
use super::*;

pub(super) fn sub_data(app: &App, u: &User) -> Value {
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
        // Xray share links of this user (Null = no Xray)
        "xray": crate::xray::panel::sub_info(app, u),
    })
}

/// One protocol of one server on the subscription page (`tunnel`: its copy through the server's tunnel)
pub(super) fn proto_row(app: &App, u: &User, n: &Node, p: &str, tunnel: bool) -> String {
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
pub(super) fn sub_user(app: &App, code: &str) -> Result<User, Response> {
    parse_code(code)
        .and_then(|(id, c)| app.db.user_by_code(id, &c))
        .ok_or_else(crate::devices::miss)
}

pub(super) async fn sub_page(
    State(app): St,
    Path(code): Path<String>,
    q: Query<HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    match sub_user(&app, &code) {
        Ok(u) => sub_open(&app, u, q.0.get("format"), &h).await,
        Err(r) => r,
    }
}

/// The account's one address: the page for a browser, the configs for an app in the form it reads (or `format` names)
pub(super) async fn sub_open(
    app: &App,
    u: User,
    format: Option<&String>,
    h: &HeaderMap,
) -> Response {
    use crate::formats::Format;
    crate::devices::note(app, &u, h);
    let sealed = crate::devices::wants_seal(h);
    let ua = util::user_agent(h);
    let f = match format.filter(|f| !f.is_empty()) {
        // the Kanki app reads the data block of the page (its direct WireGuard is only there), sealed
        _ if sealed => Format::Page,
        Some(f) => match Format::named(f) {
            Some(f) => f,
            None => {
                return err(
                    StatusCode::BAD_REQUEST,
                    "format: links, plain, clash, singbox, xray, wireguard, amneziawg or page",
                )
            }
        },
        // 4.2: an old link with the code in it works in a V2Ray app too (it got the page's HTML)
        None if v2_client(h) => Format::of_app(&ua),
        None => Format::Page,
    };
    if f != Format::Page {
        return crate::formats::reply(app, &u, f, &ua);
    }
    let r = sub_page_of(app, &u, sealed);
    crate::devices::reply(h, &u.sub_code(), r).await
}

pub(super) fn sub_page_of(app: &App, u: &User, sealed: bool) -> Response {
    // 3.77: a browser gets the account page (sub.html); the Kanki app (sealed) keeps the page it reads
    if !sealed {
        // 4.2: a Kanki VPN account has only the app's activation code (the bot gives it), never a page
        return if u.shows_v2() || u.shows_wg() {
            web_page(app, u)
        } else {
            crate::devices::miss()
        };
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
        include_str!("../../../assets/sub/app-page.html"),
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

/// The browser's account page (`assets/sub/sub.html`), 4.2: one card with what is left, then tabs: the subscription link
/// and its QR code, the apps with one-tap import, and every config by itself (V2Ray); the AmneziaVPN backup and each
/// Amnezia / WireGuard file (PRO). No link with a secret is in the markup: a copy fetches its text when it is tapped.
pub(super) fn web_page(app: &App, u: &User) -> Response {
    let page = fill(
        include_str!("../../../assets/sub/sub.html"),
        &[
            ("TITLE", esc(&u.username)),
            ("SUB", esc(&u.sub_code())),
            ("DATA", script_json(&web_data(app, u))),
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

/// What a V2Ray link is, for the page's row: its protocol, its security and its way («VLESS», «REALITY», «XHTTP»)
pub(super) fn link_tags(link: &str) -> Vec<String> {
    let (scheme, rest) = link.split_once("://").unwrap_or((link, ""));
    let mut v = vec![match scheme {
        "hysteria2" | "hy2" => "HY2".to_string(),
        x => x.to_ascii_uppercase(),
    }];
    let q = rest.split('#').next().unwrap_or("");
    let of = |k: &str| {
        q.split_once('?')
            .and_then(|(_, q)| q.split('&').find_map(|p| p.strip_prefix(k)))
            .unwrap_or("")
            .to_ascii_uppercase()
    };
    if scheme != "hysteria2" && scheme != "hy2" {
        for x in [of("security="), of("type=")] {
            if !["", "NONE", "TCP", "RAW"].contains(&x.as_str()) {
                v.push(x);
            }
        }
    }
    v
}

/// A link's own name (after its `#`; a vmess one keeps it inside), else the country's
pub(super) fn link_name(link: &str, cc: &str) -> String {
    let own = match link.strip_prefix("vmess://") {
        Some(b) => util::b64decode(b.trim())
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v["ps"].as_str().map(|s| s.to_string()))
            .unwrap_or_default(),
        None => util::pct_decode(link.split_once('#').map(|x| x.1).unwrap_or("")),
    };
    if own.trim().is_empty() {
        format!("{} {}", crate::amnezia::flag(cc), country_label(cc))
    } else {
        own
    }
}

/// Every V2Ray link of the account in the page's order, with its exit country
pub(super) fn v2_list(app: &App, u: &User) -> Vec<(String, String)> {
    v2_groups(app, u)
        .into_iter()
        .flat_map(|(cc, l)| l.into_iter().map(move |x| (cc.clone(), x)))
        .collect()
}

/// What the browser's page shows, and nothing more: the account's summary, each V2Ray config (its name and what it is,
/// never the link), each WireGuard / AmneziaWG file (its readable name, route and fetch address) and whether a backup
/// exists
pub(crate) fn web_data(app: &App, u: &User) -> Value {
    let sub = u.sub_code();
    let v2: Vec<Value> = v2_list(app, u)
        .into_iter()
        .map(|(cc, l)| json!({ "cc": cc, "name": link_name(&l, &cc), "tags": link_tags(&l) }))
        .collect();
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
    // 3.82: each tier only its own: V2Ray (basic) · the AmneziaVPN backup and the files (pro); an account from before
    // keeps what 3.81 showed it (`User::shows_*`)
    let (show_v2, show_wg) = (u.shows_v2(), u.shows_wg());
    let backup = show_wg && (u.has_proto("wg") || u.has_proto("awg") || u.has_proto("xray"));
    if !show_wg {
        wg.clear();
    }
    let v2 = if show_v2 { v2 } else { vec![] };
    json!({
        "sub": sub, "username": u.username, "status": u.status(), "active": u.active(),
        "tier": u.tier().as_str(), "tier_name": u.tier().label(), "strict": u.strict,
        "sections": { "v2ray": show_v2, "amnezia": backup, "wg": wg.iter().any(|x| x["proto"] == "WG") },
        "limit_gb": u.limit_gb, "used_gb": (u.used_gb() * 100.0).round() / 100.0, "expires_ts": u.expires_at, "max_conn": u.max_conn,
        "last_seen": u.last_seen, "support": app.db.get("support"),
        // the link to copy: the hashed one (never the code in a URL), on the Iran host when one serves it
        "link": account_link(app, u),
        "v2": v2, "wg": wg, "amnezia": backup,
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

/// The admin's own Android download link (`app_link`) when it is a plain `https://` URL; "" otherwise
pub(crate) fn app_link(app: &App) -> String {
    safe_link(&app.db.get("app_link"))
}

/// A link shown to customers: `https://`, short, nothing that breaks out of an attribute or a message
pub(super) fn safe_link(l: &str) -> String {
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
