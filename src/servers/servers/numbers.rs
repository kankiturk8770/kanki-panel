//! The ports of the cores: who holds which, what clashes, a move that nobody is cut off by
use super::*;

/// One VPN port a server uses: (node id, protocol, UDP port)
#[derive(Clone, Debug, PartialEq)]
pub struct Use {
    pub node: String,
    pub proto: &'static str,
    pub port: u16,
}

/// every protocol with a port of its own per server: [WireGuard, AmneziaWG, Hysteria2]
pub const PROTOS: [&str; 3] = ["wg", "awg", "hy2"];

pub(super) fn num(v: &Value) -> Option<u16> {
    v.as_u64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0)
}

/// The VPN ports of one node, from what it reported
pub(super) fn node_uses(n: &Node) -> Vec<Use> {
    let i = crate::api::node_info(n);
    let has = |k: &str| i[k].as_str().map(|s| !s.is_empty()).unwrap_or(false);
    let mut v = vec![];
    let mut push = |proto: &'static str, p: Option<u16>| {
        if let Some(port) = p {
            v.push(Use {
                node: n.id.clone(),
                proto,
                port,
            });
        }
    };
    push(
        "wg",
        if has("wg_pub") {
            num(&i["wg_port"])
        } else {
            None
        },
    );
    push(
        "awg",
        if has("awg_pub") {
            num(&i["awg_port"])
        } else {
            None
        },
    );
    push("hy2", num(&i["hy2_port"]));
    v
}

/// Every VPN port of every server; the panel server first, then the others in the order they joined
pub(crate) fn all_uses(app: &App) -> Vec<Use> {
    let mut nodes = app.db.nodes();
    nodes.sort_by_key(|n| n.id != "local");
    nodes.iter().flat_map(node_uses).collect()
}

/// The clashes: one server with the same UDP port for two of its cores (3.58.1: the same port on two different
/// servers is no clash, each server is its own machine and a tunnel can bring any port to any port).
/// [(port, [(node, proto)])]
pub fn clashes(uses: &[Use]) -> Vec<(u16, Vec<(String, &'static str)>)> {
    let mut by: Vec<(u16, Vec<(String, &'static str)>)> = vec![];
    for u in uses {
        match by
            .iter_mut()
            .find(|(p, v)| *p == u.port && v[0].0 == u.node)
        {
            Some((_, v)) => v.push((u.node.clone(), u.proto)),
            None => by.push((u.port, vec![(u.node.clone(), u.proto)])),
        }
    }
    by.retain(|(_, v)| v.len() > 1);
    by
}

/// Free ports for a new server, one per `PROTOS`: [WireGuard, AmneziaWG, Hysteria2]
pub fn allocate(app: &App) -> Vec<u16> {
    let mut t = ports::numbers(&ports::book(app));
    PROTOS.iter().map(|p| ports::pick(&mut t, p)).collect()
}

/// 3.85: whether a server's answer to a port change moved `proto`: its own entry of `status` (`{"ok": true}` or
/// `{"ok": false, "error": ...}`). An answer without one (refused as a whole, or an agent from before) moved it
/// only when the whole answer is ok.
pub(super) fn port_moved(v: &Value, proto: &str) -> Result<(), String> {
    let st = &v["status"][proto];
    if st.is_object() {
        return if st["ok"].as_bool() == Some(true) {
            Ok(())
        } else {
            Err(st["error"].as_str().unwrap_or("not changed").to_string())
        };
    }
    // an agent from before 3.85: no status; its errors name the protocol first ("hy2: UDP port 1 is already in use")
    let own = v["errors"].as_array().and_then(|a| {
        a.iter()
            .filter_map(|x| x.as_str())
            .find(|e| e.split(':').next() == Some(proto))
            .map(|e| e.to_string())
    });
    if let Some(e) = own {
        return Err(e);
    }
    if v["ok"].as_bool() == Some(true) && v["error"].is_null() {
        return Ok(());
    }
    let why = v["error"].as_str().map(|e| e.to_string()).or_else(|| {
        v["errors"].as_array().map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        })
    });
    Err(why
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| "the server refused the change".into()))
}

/// 3.85: the moves that end the clashes: on one server, the first core keeps a port and every other core of that
/// server on it moves (`first == u.node` skipped exactly these: the clash is always within one server). `only`:
/// only that server's cores move. [(node, proto, old, new)]
pub(super) fn plan_moves(
    uses: &[Use],
    t: &mut HashSet<u16>,
    only: Option<&str>,
) -> Vec<(String, &'static str, u16, u16)> {
    let mut held: HashSet<(String, u16)> = HashSet::new();
    let mut moves = vec![];
    for u in uses {
        if held.insert((u.node.clone(), u.port)) || only.is_some_and(|o| o != u.node) {
            continue;
        }
        let new = ports::pick(t, u.proto);
        if new > 0 {
            moves.push((u.node.clone(), u.proto, u.port, new));
        }
    }
    moves
}

/// Moves the VPN ports that clash with another server. `only`: move only that node's ports (a server
/// that just joined); None: every clash, the server that had the port first keeps it.
pub async fn fix_ports_of(app: &Arc<App>, only: Option<&str>) -> Value {
    let uses = all_uses(app);
    let mut t = ports::numbers(&ports::book(app));
    let mut report = vec![];
    // a port a tunnel of the controller brings to the server stays: the tunnel would lose it
    let moves: Vec<_> = plan_moves(&uses, &mut t, only)
        .into_iter()
        .filter(|(nid, p, old, new)| {
            let held = agent_of(app, nid).and_then(|a| crate::tunnelapi::carried_to(&a, *old, false));
            if let Some(tn) = &held {
                report.push(json!({ "server": nid, "proto": p, "old": old, "new": new, "ok": false,
                    "error": format!("the tunnel {} carries this port: change the tunnel first", tn) }));
            }
            held.is_none()
        })
        .collect();
    let mut by_node: HashMap<String, Vec<(&'static str, u16, u16)>> = HashMap::new();
    for (n, p, o, nw) in &moves {
        by_node.entry(n.clone()).or_default().push((p, *o, *nw));
    }
    for (nid, list) in by_node {
        let Some(n) = app.db.node(&nid) else { continue };
        let mut body = json!({});
        for (p, _, nw) in list.iter() {
            body[*p] = json!(nw);
        }
        let answer = if body.as_object().map(|o| !o.is_empty()).unwrap_or(false) {
            if nid == "local" {
                let b = body.clone();
                tokio::task::spawn_blocking(move || crate::admin::set_ports(&b))
                    .await
                    .ok()
            } else {
                crate::nodecall::remote_post_json(app, &n, "/agent/ports", &body).await
            }
        } else {
            None
        };
        for (p, old, new) in list {
            let moved = match &answer {
                Some(v) => port_moved(v, p),
                None => {
                    Err("the server did not answer (update its agent, then try again)".to_string())
                }
            };
            let failed = moved.is_err();
            report.push(json!({ "server": n.name, "proto": p, "old": old, "new": new, "ok": !failed, "error": moved.err().unwrap_or_default() }));
        }
    }
    if !report.is_empty() {
        crate::api::spawn_sync(app);
    }
    json!({ "ok": true, "moved": report })
}

pub(super) async fn fix_ports(State(app): St, h: HeaderMap) -> Response {
    guard!(app, h, "nodes");
    Json(fix_ports_of(&app, None).await).into_response()
}

/// The ports a server's agent reported listening on (with the program and its unit), or Null when it has not said
pub(super) fn listen_json(sid: &str) -> Value {
    match tp::listening_on(sid) {
        Some(l) => json!(l
            .into_iter()
            .map(|(port, udp, prog, unit)| json!({ "port": port, "proto": if udp { "UDP" } else { "TCP" }, "prog": prog, "unit": unit }))
            .collect::<Vec<_>>()),
        None => Value::Null,
    }
}

pub(super) fn ports_json(uses: &[Use], nid: &str) -> Value {
    let mut m = json!({});
    for u in uses.iter().filter(|u| u.node == nid) {
        m[u.proto] = json!(u.port);
    }
    m
}

/// [WireGuard, AmneziaWG, Hysteria2] ports node `nid` uses now (0 = none known)
pub(super) fn node_ports(app: &App, nid: &str) -> Vec<u16> {
    let info = app
        .db
        .node(nid)
        .map(|n| crate::api::node_info(&n))
        .unwrap_or(Value::Null);
    // a number out of the port range is no port (it was cut to 16 bits: 65537 read as 1)
    let p = |k: &str| {
        info[k]
            .as_str()
            .and_then(|x| x.trim().parse().ok())
            .or_else(|| info[k].as_u64().and_then(|x| u16::try_from(x).ok()))
            .unwrap_or(0)
    };
    vec![p("wg_port"), p("awg_port"), p("hy2_port")]
}

/// The planned ports with each one the node reports now (non-zero) in its place
pub(super) fn merge_ports(planned: &[u16], now: &[u16]) -> Vec<u16> {
    (0..PROTOS.len())
        .map(|i| {
            now.get(i)
                .copied()
                .filter(|p| *p > 0)
                .or_else(|| planned.get(i).copied())
                .unwrap_or(0)
        })
        .collect()
}

/// { wg?, awg?, hy2? }: new ports for this server's VPN. A port another server (or another
/// protocol here) uses is refused, so a tunnel entry can always carry every server.
pub(super) async fn set_ports(
    State(app): St,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> Response {
    guard!(app, h, "nodes");
    let nid = match node_of_key(&app, &id) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let Some(n) = app.db.node(&nid) else {
        return err(StatusCode::NOT_FOUND, "unknown server");
    };
    let mut want: Vec<(&'static str, u16)> = vec![];
    for p in PROTOS {
        if b[p].is_null() {
            continue;
        }
        match num(&b[p]) {
            Some(port) => want.push((p, port)),
            None => return err(StatusCode::BAD_REQUEST, "a port must be 1-65535"),
        }
    }
    for (i, (_, port)) in want.iter().enumerate() {
        if want.iter().skip(i + 1).any(|(_, q)| q == port) {
            return err(
                StatusCode::BAD_REQUEST,
                "two protocols cannot share one port",
            );
        }
    }
    // a port no other server, core, inbound, tunnel or program of the panel has (a tunnel entry can then carry them
    // all); only the port the core has now is its own
    let old_ports: HashMap<&str, u16> = all_uses(&app)
        .into_iter()
        .filter(|u| u.node == nid)
        .map(|u| (u.proto, u.port))
        .collect();
    let book = ports::book(&app);
    let own = agent_of(&app, &nid).unwrap_or_else(|| format!("node:{}", nid));
    let names = tp::server_names(&app);
    for (p, port) in want.iter() {
        if old_ports.get(p) == Some(port) {
            continue;
        }
        // the port kept for this very core is its own too
        let holds: Vec<ports::Hold> = book
            .iter()
            .filter(|h| !(h.kind == ports::Kind::Planned && h.server == own && h.id == *p))
            .cloned()
            .collect();
        if ports::numbers(&holds).contains(port) {
            let who = holds
                .iter()
                .find(|h| h.port == *port)
                .map(|h| {
                    let on = names.get(&h.server).cloned().unwrap_or_else(|| {
                        if h.server == "local" {
                            tp::local_name(&app)
                        } else {
                            h.server.clone()
                        }
                    });
                    format!("{} ({})", on, h.name)
                })
                .unwrap_or_else(|| "a tunnel, or it is a well-known port".into());
            return err(
                StatusCode::CONFLICT,
                &format!("port {} is already used by {}", port, who),
            );
        }
        // the old port is brought here by a tunnel of the controller: it would lose it
        let carried = old_ports.get(p).copied().filter(|o| *o > 0).and_then(|o| {
            agent_of(&app, &nid).and_then(|a| crate::tunnelapi::carried_to(&a, o, false))
        });
        if let Some(tn) = carried {
            return err(
                StatusCode::CONFLICT,
                &format!(
                    "the tunnel {} carries this port: change the tunnel first",
                    tn
                ),
            );
        }
    }
    let mut body = json!({});
    for (p, port) in want.iter() {
        body[*p] = json!(port);
    }
    let mut errors: Vec<String> = vec![];
    if body.as_object().map(|o| !o.is_empty()).unwrap_or(false) {
        let r = if nid == "local" {
            let b2 = body.clone();
            tokio::task::spawn_blocking(move || crate::admin::set_ports(&b2))
                .await
                .ok()
        } else {
            crate::nodecall::remote_post_json(&app, &n, "/agent/ports", &body).await
        };
        for (p, _) in want.iter() {
            let moved = match &r {
                Some(v) => port_moved(v, p),
                None => Err(
                    "the server did not answer: press Update agent on it, then try again".into(),
                ),
            };
            if let Err(e) = moved {
                errors.push(format!("{}: {}", crate::access::core_name(p), e));
            }
        }
    }
    crate::api::spawn_sync(&app);
    if errors.is_empty() {
        crate::events::acted(&app, &id, "ports");
        Json(json!({ "ok": true })).into_response()
    } else {
        err(StatusCode::BAD_GATEWAY, &errors.join("; "))
    }
}
