//! The panel's own settings, checked before they are kept
use super::*;

/// The settings the web panel changes (those of each core are in `corecfg::keys`; the sales bot's are changed only in its
/// chat, `bot/sales/admin_settings.rs`)
pub(super) const SETTING_KEYS: &[&str] = &[
    "dns",
    "mtu",
    "default_protocols",
    "default_tier",
    "backup_on",
    "panel_name",
    "lang",
    "theme",
    "color",
    "refresh",
    "endpoint",
    "sub_base",
    "awg_compat",
    "conn_limit_on",
    // ready values of the "New user" form
    "def_gb",
    "def_days",
    "def_conns",
    // automatic MTU (mtu.rs): on/off and the largest packet on the mobile network
    "mtu_auto",
    "mtu_budget",
    // plain WireGuard through the Iran tunnels on or off
    "wg_tunnel_on",
];

/// "owner/repo" with only the characters GitHub allows (never "." or "..": the name goes into a URL path)
pub(super) fn valid_repo(r: &str) -> bool {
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

pub(super) async fn settings_get(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    let mut m = serde_json::Map::new();
    for k in setting_keys() {
        m.insert(k.to_string(), json!(app.db.get(k)));
    }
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
pub(super) const STALE_TTL: i64 = 300;

/// (3.58.1) The default address (`endpoint`) points to no server of this panel: it resolves, but none of its
/// IPs is the IP of a VPN server, a tunnel server or the panel itself (an old server that is gone).
/// Unknown (no endpoint, does not resolve) = false: only a sure mismatch is shown.
/// 3.85: the names are looked up together (not one after another, 3 s each), IPv6 addresses are read whole, and
/// the answer is kept for `STALE_TTL` for the same address and servers.
pub(super) async fn endpoint_stale(app: &App) -> bool {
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

/// Every setting the pages read and save
pub(super) fn setting_keys() -> impl Iterator<Item = &'static str> {
    SETTING_KEYS.iter().copied().chain(crate::corecfg::keys())
}

pub(super) async fn settings_put(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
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
        let Some(k) = setting_keys().find(|x| *x == k) else {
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
    if t.chars().any(|c| c.is_control() && !matches!(k, "pricing")) {
        return Err("no line breaks or control characters".into());
    }
    if let Some(r) = crate::corecfg::check(k, t) {
        return r;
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
        "sub_base" | "app_link" | "win_link" => url(t)?,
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
        "mtu_budget" | "def_days" | "def_conns" => {
            let (lo, hi) = match k {
                "mtu_budget" => (1300, 1500),
                "def_days" => (1, 36_500),
                _ => (0, 1000),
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
pub(super) async fn mtu_report(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    Json(crate::mtu::report(&app)).into_response()
}

pub(super) async fn apply_endpoint_all(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "settings");
    match app.db.exec("UPDATE nodes SET endpoint_mode='panel'", &[]) {
        Ok(_) => Json(json!({"ok": true})).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}
