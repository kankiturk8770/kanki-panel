//! Servers reached straight or through a tunnel
use super::*;

/// The direct names of the servers (fr.example.com …), the IP each must point at and whether it does
pub(super) async fn direct_get(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    Json(crate::direct::table(&app)).into_response()
}

/// { base: "example.com" } ("" = the panel domain without its first label)
pub(super) async fn direct_put(State(app): St, h: HeaderMap, Json(b): Json<Value>) -> Response {
    guard!(app, h, "nodes");
    let v = b["base"]
        .as_str()
        .unwrap_or("")
        .trim()
        .trim_matches('.')
        .to_ascii_lowercase();
    let ok = v.is_empty()
        || (v.contains('.')
            && v.len() <= 200
            && v.split('.').all(|l| {
                !l.is_empty()
                    && l.len() <= 63
                    && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            }));
    if !ok {
        return err(StatusCode::BAD_REQUEST, "not a domain (like example.com)");
    }
    app.db.set(crate::direct::BASE_KEY, &v);
    Json(crate::direct::table(&app)).into_response()
}

/// Servers installed before 3.9 (a node and an agent on the same machine, added apart) are found and
/// linked: same address, or the agent reports from an IP the node's name resolves to.
pub async fn auto_link(app: &App) {
    let mut list = tp::servers(app);
    let nodes: Vec<Node> = app
        .db
        .nodes()
        .into_iter()
        .filter(|n| n.id != "local")
        .collect();
    let ids: HashSet<String> = nodes.iter().map(|n| n.id.clone()).collect();
    let mut changed = false;
    for s in list
        .iter_mut()
        .filter(|s| !s.node.is_empty() && !ids.contains(&s.node))
    {
        s.node.clear();
        changed = true;
    }
    let linked: HashSet<String> = list
        .iter()
        .map(|s| s.node.clone())
        .filter(|x| !x.is_empty())
        .collect();
    for n in nodes.iter().filter(|n| !linked.contains(&n.id)) {
        let host = node_host(n);
        if host.is_empty() {
            continue;
        }
        // a resolver that does not answer must not hold the loop (each name gets 5 s)
        let ips: Vec<String> = match tokio::time::timeout(
            std::time::Duration::from_secs(5),
            tokio::net::lookup_host((host.as_str(), 443u16)),
        )
        .await
        {
            Ok(Ok(it)) => it.map(|a| a.ip().to_string()).collect(),
            Ok(Err(e)) => {
                eprintln!("servers: {} does not resolve: {}", host, e);
                vec![]
            }
            Err(_) => {
                eprintln!("servers: {} did not resolve in time", host);
                vec![]
            }
        };
        let hit = list.iter_mut().find(|s| {
            if !s.node.is_empty() || !s.join.is_empty() {
                return false;
            }
            let ip = tp::agent_state(&s.id).map(|x| x.2).unwrap_or_default();
            s.addr.trim().to_lowercase() == host
                || (!ip.is_empty() && (ips.contains(&ip) || ip == host))
        });
        if let Some(s) = hit {
            s.node = n.id.clone();
            changed = true;
        }
    }
    if changed {
        // the name lookups above take time: a server added or changed meanwhile must not be lost, so only
        // the links found here go into the list as it is now
        let links: HashMap<String, String> = list.into_iter().map(|s| (s.id, s.node)).collect();
        let _edit = tp::servers_edit();
        let mut now_list = tp::servers(app);
        for s in now_list.iter_mut() {
            if let Some(node) = links.get(&s.id) {
                let gone = !s.node.is_empty() && !ids.contains(&s.node);
                if s.node.is_empty() || gone {
                    s.node = node.clone();
                }
            }
        }
        tp::save_servers(app, &now_list);
    }
}

pub async fn link_loop(app: Arc<App>) {
    tokio::time::sleep(std::time::Duration::from_secs(20)).await;
    loop {
        // while the panel moves to another server its lists are frozen: nothing is linked meanwhile
        if !crate::migrate::frozen() {
            auto_link(&app).await;
        }
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}
