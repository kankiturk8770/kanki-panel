//! The panel's Xray page: settings and servers.
use super::*;

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/api/xray", get(get_all).put(put_settings))
        .route("/api/xray/servers", post(put_server))
        .route("/api/xray/servers/:id", delete(del_server))
        .route("/api/xray/servers/:id/repair", post(repair_server))
        .route("/api/xray/inbounds", post(put_inbound))
        .route("/api/xray/inbounds/:id", delete(del_inbound))
        .route("/api/xray/inbounds/:id/reset", post(reset_inbound))
        .route("/api/xray/inbounds/:id/clone", post(clone_inbound))
        .route("/api/xray/inbounds/:id/clients", get(inbound_clients))
        .route("/api/xray/inbounds/:id/json", get(inbound_preview))
        .route(
            "/api/xray/inbounds/:id/client/:uid",
            get(inbound_client_config),
        )
        .route("/api/xray/outs/check", post(check_out))
        .route("/api/xray/keys", post(new_keys))
        .route("/api/xray/reality/test", post(reality_test))
        .route("/api/xray/config/:id", get(preview))
        .route("/tunnel/xraybin", post(agent_xraybin))
}

pub(super) async fn get_all(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    let s = settings(&app);
    let mut names = crate::agents::server_names(&app);
    names.insert(
        "local".into(),
        app.env
            .get("LOCAL_NAME")
            .cloned()
            .filter(|x| !x.is_empty())
            .unwrap_or_else(|| "Main".into()),
    );
    let locs = crate::agents::server_locs(&app);
    let st = last_status()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let servers: Vec<Value> = s
        .servers
        .iter()
        .map(|x| {
            let (at, status) = st.get(&x.server).cloned().unwrap_or((0, Value::Null));
            json!({ "server": x.server, "name": names.get(&x.server).cloned().unwrap_or_default(), "address": x.address,
                "effective": server_address(&app, &s, &x.server), "status": status, "status_at": at, "ssl": x.ssl,
                "domain": server_domain(&s, &x.server), "cdn": server_cdn(&s, &x.server) })
        })
        .collect();
    let users = xray_users(&app);
    let nodes: HashMap<&str, Option<crate::db::Node>> = s
        .servers
        .iter()
        .map(|x| (x.server.as_str(), node_beside(&app, &x.server)))
        .collect();
    let totals = ib_traffic(&app);
    let inbounds: Vec<Value> = s
        .inbounds
        .iter()
        .map(|ib| {
            let mut v = serde_json::to_value(ib).unwrap_or(json!({}));
            let node = nodes.get(ib.server.as_str()).and_then(|n| n.as_ref());
            v["clients"] = json!(users
                .iter()
                .filter(|u| (ib.only.is_empty() || ib.only.contains(&u.id)) && on_server(node, u))
                .count());
            // its REALITY target sits on a CDN that serves other sites too (which one)
            v["relay"] = json!(relay_of(ib));
            let used = totals.get(&ib.id).copied().unwrap_or(0);
            v["traffic"] = json!(used);
            v["state"] = json!(ib_state(ib, used));
            // automatic SSL: the server says which certificates it has (and why one failed)
            if ib.acme {
                if let Some((_, sv)) = st.get(&ib.server) {
                    let have = sv["certs"]
                        .as_array()
                        .map(|a| a.iter().any(|d| d.as_str() == Some(ib.sni.as_str())))
                        .unwrap_or(false);
                    v["cert_err"] = sv["cert_errors"][&ib.sni].clone();
                    if !have && ib.enabled && v["state"] == "" {
                        v["state"] = json!("nocert");
                    }
                }
            }
            v["server_name"] = json!(names.get(&ib.server).cloned().unwrap_or_default());
            // can it go through a CDN ("" = yes), and is its CDN copy really in the users' links
            let cdn = server_cdn(&s, &ib.server);
            v["cdn_unfit"] = json!(cdn_unfit(ib, &cdn));
            v["cdn_live"] = json!(ib.cdn && !cdn.is_empty() && cdn_unfit(ib, &cdn).is_empty());
            // the private keys never leave the panel in a listing
            v["key"] = json!(if ib.key.is_empty() { "" } else { "set" });
            v["private"] = json!(if ib.private.is_empty() { "" } else { "set" });
            v["enc_private"] = json!(if ib.enc_private.is_empty() { "" } else { "set" });
            for k in ["ech_keys", "mldsa_seed", "pass"] {
                if v["more"][k].as_str().is_some_and(|x| !x.is_empty()) {
                    v["more"][k] = json!("set");
                }
            }
            v["refused"] = json!(refused_by_apps(ib));
            v
        })
        .collect();
    let all_users = app.db.users();
    let uname: HashMap<i64, String> = all_users
        .iter()
        .map(|u| (u.id, u.username.clone()))
        .collect();
    let mut online = vec![];
    for (sid, (_, v)) in st.iter() {
        for id in v["online"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_i64())
        {
            online.push(json!({ "id": id, "name": uname.get(&id).cloned().unwrap_or_else(|| format!("#{}", id)), "server": names.get(sid).cloned().unwrap_or_default() }));
        }
    }
    Json(json!({
        "on": s.on, "version": s.version, "block_private": s.block_private, "block_bt": s.block_bt, "rules": s.rules, "outbounds": masked_text(&s.outbounds),
        "log_level": s.log_level, "domain_strategy": s.domain_strategy, "dns": s.dns, "ipv4": s.ipv4, "block_ads": s.block_ads, "block_ir": s.block_ir,
        "rule_list": s.rule_list, "outs": s.outs.iter().map(|o| { let mut v = serde_json::to_value(masked_out(o)).unwrap_or(json!({})); v["error"] = json!(out_state(o, &s)); v["more"]["warp"] = json!(o.more.warp.keys().collect::<Vec<_>>()); v }).collect::<Vec<_>>(),
        "default_out": s.default_out, "online": online,
        "balancers": s.balancers, "probe_url": s.probe_url, "probe_every": s.probe_every, "dns_more": s.dns_more,
        "geo": s.geo, "geos": GEO.iter().map(|g| g.0).collect::<Vec<_>>(), "block_malware": s.block_malware, "extra": s.extra, "probe_default": PROBE_URL,
        // the values that count while a field is empty, and the one Xray release the servers install
        "defaults": { "handshake": POLICY_DEFAULT.0, "conn_idle": POLICY_DEFAULT.1, "uplink_only": POLICY_DEFAULT.2, "downlink_only": POLICY_DEFAULT.3 },
        "pinned": crate::release::XRAY_VERSION, "targets": REALITY_TARGETS,
        "access_log": s.access_log, "handshake": s.handshake, "conn_idle": s.conn_idle, "uplink_only": s.uplink_only, "downlink_only": s.downlink_only,
        "servers": servers, "inbounds": inbounds, "users": users.len(),
        "agents": names.iter().map(|(k, v)| json!({ "id": k, "name": v, "loc": locs.get(k).map(|x| x.0.clone()).unwrap_or_default() })).collect::<Vec<_>>(),
        "user_list": all_users.iter().filter(|u| u.has_proto("xray")).map(|u| json!({ "id": u.id, "name": u.username })).collect::<Vec<_>>(),
    }))
    .into_response()
}

/// Tags of the server config's own inbounds and outbounds
/// Why an outbound does not work (null = it does): it cannot be built, or WARP lacks a server's account
fn out_state(o: &XOut, s: &XraySettings) -> Option<String> {
    let mut sids: Vec<&str> = s.servers.iter().map(|x| x.server.as_str()).collect();
    if o.kind != "warp" || sids.is_empty() {
        sids = vec![""];
    }
    sids.into_iter()
        .find_map(|sid| out_json(o, s.ipv4, sid).err())
}

pub(super) const RESERVED_TAGS: [&str; 6] =
    ["direct", "block", "api", "proxy", "fragment", "dns-out"];

pub(super) fn json_array_ok(t: &str) -> bool {
    t.trim().is_empty() || matches!(serde_json::from_str::<Value>(t), Ok(Value::Array(_)))
}

pub(super) async fn put_settings(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "nodes");
    // WARP: the accounts this change needs are made first (Cloudflare is asked)
    let outs: Vec<XOut> = serde_json::from_value(b["outs"].clone()).unwrap_or_default();
    let mut made = Default::default();
    if outs.iter().any(|o| o.kind == "warp") {
        let s = settings(&app);
        let outs: Vec<XOut> = outs.into_iter().map(|o| unmasked_out(o, &s.outs)).collect();
        let servers: Vec<String> = s.servers.iter().map(|x| x.server.clone()).collect();
        let r = missing(&app, &outs, &servers).await;
        if let Err(e) = r.1 {
            return err(StatusCode::BAD_GATEWAY, &format!("WARP: {}", e));
        }
        made = r.0;
    }
    off_thread(move || save_settings(&app, &b, made)).await
}

/// Checks the settings as the page sent them, tries them out and saves them (what is not in `b` stays). `warp` = the
/// accounts made for them. Blocking.
fn save_settings(
    app: &App,
    b: &Value,
    mut warp: std::collections::BTreeMap<String, std::collections::BTreeMap<String, Warp>>,
) -> Response {
    // the lists this may be tried with come first: other changes do not wait for the download
    let geo = b["geo"]
        .as_str()
        .map_or_else(|| settings(app).geo, str::to_string);
    if let Err(e) = crate::xray::tool::lists_of(&geo) {
        return err(StatusCode::BAD_GATEWAY, &e);
    }
    let (_cfg, mut s) = edit(app);
    if let Some(v) = b["on"].as_bool() {
        s.on = v;
    }
    if let Some(v) = b["version"].as_str() {
        let v = v.trim();
        // 3.85: only the pinned release is ever installed (servers refuse any other): nothing else is saved
        if !v.is_empty() && v != crate::release::XRAY_VERSION {
            return err(
                StatusCode::BAD_REQUEST,
                &format!(
                    "the Xray version is the pinned release {} (or empty)",
                    crate::release::XRAY_VERSION
                ),
            );
        }
        s.version = v.to_string();
    }
    if let Some(v) = b["block_private"].as_bool() {
        s.block_private = v;
    }
    if let Some(v) = b["block_bt"].as_bool() {
        s.block_bt = v;
    }
    if let Some(v) = b["log_level"].as_str() {
        if !["", "none", "error", "warning", "info", "debug"].contains(&v) {
            return err(
                StatusCode::BAD_REQUEST,
                "log level: none, error, warning, info or debug",
            );
        }
        s.log_level = v.to_string();
    }
    if let Some(v) = b["domain_strategy"].as_str() {
        if !["", "IPIfNonMatch", "IPOnDemand"].contains(&v) {
            return err(
                StatusCode::BAD_REQUEST,
                "domain strategy: IPIfNonMatch or IPOnDemand",
            );
        }
        s.domain_strategy = v.to_string();
    }
    if let Some(v) = b["dns"].as_str() {
        s.dns = csv(v).join(", ");
    }
    for (k, field) in [
        ("handshake", &mut s.handshake),
        ("conn_idle", &mut s.conn_idle),
        ("uplink_only", &mut s.uplink_only),
        ("downlink_only", &mut s.downlink_only),
    ] {
        if let Some(v) = b[k].as_u64() {
            if v > 3600 {
                return err(
                    StatusCode::BAD_REQUEST,
                    "connection times are 0 to 3600 seconds",
                );
            }
            *field = v as u32;
        }
    }
    for (k, field) in [
        ("ipv4", &mut s.ipv4),
        ("block_ads", &mut s.block_ads),
        ("block_ir", &mut s.block_ir),
        ("block_malware", &mut s.block_malware),
        ("access_log", &mut s.access_log),
    ] {
        if let Some(v) = b[k].as_bool() {
            *field = v;
        }
    }
    if b["outs"].is_array() {
        let outs: Vec<XOut> = match serde_json::from_value::<Vec<XOut>>(b["outs"].clone()) {
            Ok(x) => x
                .into_iter()
                .map(|o| {
                    let mut o = unmasked_out(o, &s.outs);
                    o.more.warp.extend(warp.remove(&o.tag).unwrap_or_default());
                    o
                })
                .collect(),
            Err(e) => return err(StatusCode::BAD_REQUEST, &e.to_string()),
        };
        let mut seen: Vec<String> = RESERVED_TAGS.iter().map(|x| x.to_string()).collect();
        for o in &outs {
            let t = o.tag.trim();
            if t.is_empty()
                || t.len() > 64
                || !t
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                return err(
                    StatusCode::BAD_REQUEST,
                    "an outbound tag is English letters, digits, - and _",
                );
            }
            // 3.85: the tags the server's own config uses (inbounds are "in-…") are not an outbound's
            if t.starts_with("in-") || seen.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                return err(
                    StatusCode::BAD_REQUEST,
                    &format!(
                        "the outbound tag {} is used twice (direct, block and api are taken)",
                        t
                    ),
                );
            }
            seen.push(t.to_string());
            let any = o.more.warp.keys().next().cloned().unwrap_or_default();
            if let Err(e) = out_json(o, s.ipv4, &any) {
                return err(StatusCode::BAD_REQUEST, &e);
            }
        }
        if let Err(e) = check_chain(&outs) {
            return err(StatusCode::BAD_REQUEST, &e);
        }
        s.outs = outs;
    }
    if b["rule_list"].is_array() {
        match serde_json::from_value::<Vec<XRule>>(b["rule_list"].clone()) {
            Ok(x) => s.rule_list = x,
            Err(e) => return err(StatusCode::BAD_REQUEST, &e.to_string()),
        }
    }
    if let Some(v) = b["default_out"].as_str() {
        s.default_out = v.trim().to_string();
    }
    if b["balancers"].is_array() {
        match serde_json::from_value::<Vec<XBal>>(b["balancers"].clone()) {
            Ok(x) => s.balancers = x,
            Err(e) => return err(StatusCode::BAD_REQUEST, &e.to_string()),
        }
    }
    if let Some(v) = b["probe_url"].as_str() {
        s.probe_url = v.trim().to_string();
    }
    if let Some(v) = b["probe_every"].as_u64() {
        if v > 0 && !(10..=3600).contains(&v) {
            return err(
                StatusCode::BAD_REQUEST,
                "outbounds are measured every 10 to 3600 seconds (0 = 60)",
            );
        }
        s.probe_every = v as u32;
    }
    if b["dns_more"].is_object() {
        match serde_json::from_value::<XDns>(b["dns_more"].clone()) {
            Ok(x) => s.dns_more = x,
            Err(e) => return err(StatusCode::BAD_REQUEST, &e.to_string()),
        }
    }
    if let Some(v) = b["geo"].as_str() {
        if !v.is_empty() && geo_urls(v).is_none() {
            return err(
                StatusCode::BAD_REQUEST,
                "lists: iran, loyalsoldier or empty",
            );
        }
        s.geo = v.to_string();
    }
    if b["extra"].is_object() {
        s.extra = b["extra"].as_object().cloned().unwrap_or_default();
        if let Some(k) = s.extra.keys().find(|k| !EXTRA_KEYS.contains(&k.as_str())) {
            return err(
                StatusCode::BAD_REQUEST,
                &format!(
                    "only these sections by hand: {} (not {})",
                    EXTRA_KEYS.join(", "),
                    k
                ),
            );
        }
    }
    // (a balancer or a DNS server may name an outbound that was just taken away)
    let tags: Vec<String> = ["direct", "block"]
        .iter()
        .map(|x| x.to_string())
        .chain(s.outs.iter().map(|o| o.tag.clone()))
        .collect();
    if let Err(e) = check_balancers(&s.balancers, &tags, &s.probe_url)
        .and_then(|()| check_dns(&s.dns_more, &tags))
    {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    for (k, field) in [("rules", &mut s.rules), ("outbounds", &mut s.outbounds)] {
        if let Some(v) = b[k].as_str() {
            if !json_array_ok(v) {
                return err(
                    StatusCode::BAD_REQUEST,
                    &format!("{}: a JSON array is expected", k),
                );
            }
            let v = unmasked_text(v.trim(), field);
            *field = v;
        }
    }
    // Xray itself says whether it takes the outbounds, the rules and the DNS, before anything is saved
    let any = s
        .servers
        .first()
        .map(|x| x.server.clone())
        .unwrap_or_default();
    let mut trial = build_config(&s, &any, &[]);
    trial["inbounds"] = json!([]);
    let checked = match crate::xray::tool::check_with(&trial, &s.geo) {
        Ok(c) => c,
        Err(e) => {
            return err(
                StatusCode::BAD_REQUEST,
                &format!("Xray does not take it: {}", e),
            )
        }
    };
    save(app, &s);
    Json(json!({ "ok": true, "checked": checked })).into_response()
}

pub(super) async fn put_server(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "nodes");
    let sid = b["server"].as_str().unwrap_or("").trim().to_string();
    if sid != "local" && !crate::agents::server_names(&app).contains_key(&sid) {
        return err(
            StatusCode::BAD_REQUEST,
            "pick a server (add it first with its one-line install command)",
        );
    }
    let role = crate::access::server_role(&app, &sid);
    if !role.allows("xray") {
        return err(StatusCode::CONFLICT, &role.refusal("xray"));
    }
    // 4.0: the address is the server's own main address (Servers); one sent along is still taken
    let address = b["address"]
        .as_str()
        .map(|a| a.trim().trim_matches('.').to_string())
        .unwrap_or_else(|| crate::agents::main_of(&app, &sid));
    let (_cfg, mut s) = edit(&app);
    let ssl = b["ssl"].as_bool().unwrap_or(false) && is_domain(&address);
    if b["ssl"].as_bool() == Some(true) && !address.is_empty() && !is_domain(&address) {
        return err(
            StatusCode::BAD_REQUEST,
            "SSL needs a domain (like de.example.com), not an IP",
        );
    }
    let address = if ssl {
        address.to_ascii_lowercase()
    } else {
        address
    };
    // the CDN domain is the server's own (`agents::cdn_of`): changed here too when the form sends it
    let cdn = match b.get("cdn") {
        Some(v) => match crate::agents::clean_cdn(v.as_str().unwrap_or(""), &[&address]) {
            Ok(d) => {
                crate::agents::set_cdn(&app, &sid, &d);
                d
            }
            Err(e) => return err(StatusCode::BAD_REQUEST, &e),
        },
        None => crate::agents::cdn_of(&app, &sid),
    };
    match s.servers.iter_mut().find(|x| x.server == sid) {
        Some(x) => {
            x.address = address.clone();
            x.ssl = ssl;
            x.cdn = cdn;
        }
        None => s.servers.push(XServer {
            server: sid.clone(),
            address: address.clone(),
            ssl,
            cdn,
        }),
    }
    save(&app, &s);
    Json(json!({ "ok": true })).into_response()
}

pub(super) async fn del_server(State(app): St, h: HeaderMap, Path(id): Path<String>) -> Response {
    guard!(app, h, "nodes");
    let (cfg, mut s) = edit(&app);
    if s.inbounds.iter().any(|ib| ib.server == id) {
        return err(
            StatusCode::BAD_REQUEST,
            "delete the inbounds of this server first",
        );
    }
    s.servers.retain(|x| x.server != id);
    save(&app, &s);
    drop(cfg);
    forget_reports(&id);
    crate::cleanup::tidy(&app);
    let st = crate::agents::step(&app, &id, "xray", "");
    let rid = crate::agents::track("xray", &st.name.clone(), vec![st]);
    Json(json!({ "ok": true, "removal": rid })).into_response()
}

/// Xray on server `sid` from the server's own core switch: an Xray server entry with the address it
/// reports (nothing to type); one that is already there stays as it is. Switching Xray on for a server also
/// switches Xray itself on: with it off, the ticked server got nothing and its switch still showed on.
pub(crate) fn ensure_server(app: &App, sid: &str) {
    let (_cfg, mut s) = edit(app);
    let mut changed = !s.on;
    s.on = true;
    if !s.servers.iter().any(|x| x.server == sid) {
        s.servers.push(XServer {
            server: sid.to_string(),
            ..Default::default()
        });
        changed = true;
    }
    if changed {
        save(app, &s);
    }
}

/// Does Xray run on server `sid`: Xray is on, the server is one of its servers and its role runs Xray. Switched
/// on, it is installed and runs at once, before it has an inbound (an inbound added later only changes its
/// config); before, a server without an inbound and without a domain got no Xray at all.
pub(crate) fn runs_on(app: &App, sid: &str) -> bool {
    runs(app, &settings(app), sid)
}

pub(super) fn runs(app: &App, s: &XraySettings, sid: &str) -> bool {
    s.on && s.servers.iter().any(|x| x.server == sid)
        && crate::access::server_runs(app, sid, "xray")
}

/// The main address of server `sid` changed: Xray's links use it too. A server that took its certificate for the old
/// name (`ssl`) takes one for the new name when it is a domain
pub(crate) fn set_address(app: &App, sid: &str, address: &str) {
    let (_cfg, mut s) = edit(app);
    if let Some(x) = s.servers.iter_mut().find(|x| x.server == sid) {
        x.address = address.to_string();
        x.ssl = x.ssl && is_domain(address);
        save(app, &s);
    }
}

/// Server `sid` moved from domain `old` to `new`: its Xray address follows when it was the old name (its links
/// and its certificate then use the new one)
pub(crate) fn rename_address(app: &App, sid: &str, old: &str, new: &str) {
    let (_cfg, mut s) = edit(app);
    let mut changed = false;
    for x in s.servers.iter_mut().filter(|x| x.server == sid) {
        if x.address
            .trim()
            .trim_end_matches('.')
            .eq_ignore_ascii_case(old)
        {
            x.address = new.to_string();
            changed = true;
        }
    }
    if changed {
        save(app, &s);
    }
}

/// The servers Xray should run on now, each with its last report (Null = none yet)
pub fn watched(app: &App) -> Vec<(String, Value)> {
    let st = last_status().lock().unwrap_or_else(|e| e.into_inner());
    settings(app)
        .servers
        .iter()
        .filter(|x| runs_on(app, &x.server))
        .filter_map(|x| st.get(&x.server).map(|s| (x.server.clone(), s.1.clone())))
        .collect()
}

/// Is `sid` one of the Xray servers?
pub(crate) fn has_server(app: &App, sid: &str) -> bool {
    settings(app).servers.iter().any(|x| x.server == sid)
}

/// The inbounds `stays` refuses go, and the rules stop naming them: a rule for them alone could never match again, and with
/// an empty list it would match everything. Gives their (id, server)
pub(super) fn keep_inbounds(
    s: &mut XraySettings,
    stays: impl Fn(&Inbound) -> bool,
) -> Vec<(String, String)> {
    let gone: Vec<(String, String)> = s
        .inbounds
        .iter()
        .filter(|ib| !stays(ib))
        .map(|ib| (ib.id.clone(), ib.server.clone()))
        .collect();
    let is_gone = |id: &str| gone.iter().any(|(g, _)| g == id);
    s.inbounds.retain(|ib| !is_gone(&ib.id));
    s.rule_list.retain_mut(|r| {
        let had = r.inbound.len();
        r.inbound.retain(|id| !is_gone(id));
        had == 0 || !r.inbound.is_empty()
    });
    gone
}

/// The Xray entries, the inbounds and the WARP accounts of the servers `live` does not know go (the agent of a removed
/// server takes Xray off and closes the inbound ports); says what went
pub(crate) fn keep_servers(app: &App, live: impl Fn(&str) -> bool) -> Vec<String> {
    let (_cfg, mut s) = edit(app);
    let mut gone: Vec<String> = keep_inbounds(&mut s, |ib| live(&ib.server))
        .into_iter()
        .map(|(id, sid)| format!("the inbound {} of {}", id, sid))
        .collect();
    s.servers.retain(|x| {
        let stays = live(&x.server);
        if !stays {
            gone.push(format!("the Xray of {}", x.server));
        }
        stays
    });
    for o in s.outs.iter_mut() {
        o.more.warp.retain(|sid, _| {
            let stays = live(sid);
            if !stays {
                gone.push(format!("the WARP account of {} in {}", sid, o.tag));
            }
            stays
        });
    }
    if !gone.is_empty() {
        save(app, &s);
    }
    gone
}

/// The typed link address of the inbounds whose users were sent through an address that is gone (`gone`): their links
/// say the server's own address again. Gives the servers of those inbounds
pub(crate) fn leave_hosts(app: &App, gone: impl Fn(&str) -> bool) -> Vec<String> {
    let (_cfg, mut s) = edit(app);
    let mut out = vec![];
    for ib in s.inbounds.iter_mut().filter(|ib| gone(&ib.link_host)) {
        ib.link_host.clear();
        ib.link_port = 0;
        ib.link_tls = false;
        ib.link_sni.clear();
        out.push(ib.server.clone());
    }
    if !out.is_empty() {
        save(app, &s);
    }
    out
}

/// The address the links of server `sid` say ("" = none was typed)
pub(crate) fn typed_address(app: &App, sid: &str) -> String {
    settings(app)
        .servers
        .into_iter()
        .find(|x| x.server == sid)
        .map(|x| x.address)
        .unwrap_or_default()
}

/// A PEM certificate chain and its private key that rustls takes as a server identity
pub(super) fn check_pem_pair(cert: &str, key: &str) -> Result<(), String> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    if cert.trim().is_empty() || key.trim().is_empty() {
        return Err("no certificate yet".into());
    }
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert.as_bytes())
        .filter_map(|c| c.ok())
        .collect();
    if certs.is_empty() {
        return Err("no certificate in the PEM".into());
    }
    let key = PrivateKeyDer::from_pem_slice(key.as_bytes())
        .map_err(|e| format!("private key: {:?}", e))?;
    rustls::ServerConfig::builder_with_provider(crate::util::tls_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map(|_| ())
        .map_err(|e| e.to_string())
}
